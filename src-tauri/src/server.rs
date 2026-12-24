//! The page's API on 127.0.0.1:4003: the same routes and messages the Node server had, so the
//! page is unchanged. Only this Mac and only Hunt's own page: the Host check stops DNS
//! rebinding, the Origin check stops other websites (a form POST or a WebSocket needs no CORS),
//! and the key (auth.rs) stops other processes on this Mac.

#[cfg(not(target_os = "macos"))]
use crate::other::libc;
use crate::state::ctx;
use crate::util::{find_bin, pid_of, run, secs, shq, ApiErr, Get};
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Path, Request};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

/// 4003, or HUNT_PORT (a second copy side by side, for tests)
pub fn port() -> u16 {
    static P: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *P.get_or_init(|| crate::migration::var("HUNT_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(4003))
}

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), Json(json!({ "error": self.msg }))).into_response()
    }
}

type R = Result<Json<Value>, ApiErr>;

fn own(headers: &HeaderMap) -> bool {
    let p = port();
    let ok = |v: &str| v == format!("localhost:{p}") || v == format!("127.0.0.1:{p}");
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    ok(host) && origin.is_none_or(|o| ok(o.trim_start_matches("http://")))
}

async fn guard(req: Request, next: Next) -> Response {
    if !own(req.headers()) { return StatusCode::FORBIDDEN.into_response(); }
    if !crate::auth::allows(req.uri().path(), req.headers()) {
        // a page goes to the lock screen, whose button gets the key again; the API just says no
        let page = matches!(req.uri().path(), "/" | "/history") && !req.headers().contains_key(header::UPGRADE);
        return if page { Redirect::to("/lock").into_response() } else { (StatusCode::UNAUTHORIZED, "Hunt is locked").into_response() };
    }
    let path = req.uri().path();
    if ctx().demo && (path.starts_with("/api/logs/") || path.ends_with("/open-in-terminal")
        || matches!(path, "/api/open-editor" | "/api/open-terminal")) {
        return ApiErr::new(403, "Disabled in demo mode").into_response();
    }
    next.run(req).await
}

/// express.json(): a JSON object body, or {} when there's none or it isn't JSON
fn body(b: &Bytes) -> Value {
    serde_json::from_slice::<Value>(b).ok().filter(|v| v.is_object()).unwrap_or_else(|| json!({}))
}

pub fn router() -> Router {
    let r = Router::new();
    #[cfg(target_os = "macos")]
    let r = r
        .route("/api/alerts", get(|| async { Json(ctx().alerts.list(ctx())) }))
        .route("/api/alerts/{action}", post(|Path(a): Path<String>, b: Bytes| async move { ctx().alerts.action(ctx(), &a, &body(&b)).await.map(Json) }));
    r
        .route("/", get(root))
        .route("/index.html", get(|| appearance_page("public/index.html")))
        .route("/history", get(|| appearance_page("views/history.html")))
        .route("/lock", get(|| file(ctx().res.join("views/lock.html"))))
        .route("/lock/icon.png", get(|| async {
            ([(axum::http::header::CONTENT_TYPE, "image/png")], include_bytes!("../icons/128x128@2x.png").as_slice())
        }))
        .route("/__auth/{key}", get(enter))
        .route("/api/ping", get(|| async { Json(json!({ "ok": true })) }))
        .route("/api/ports", get(ports))
        .route("/api/version", get(|| async { let c = ctx(); Json(json!({ "version": c.version, "build": c.build })) }))
        .route("/api/update", get(|| async { crate::update::check().await.map(Json) }))
        .route("/api/update/install", post(|| async { crate::update::install().await.map(Json) }))
        .route("/api/relaunch", post(|| async { crate::update::relaunch().map(Json) }))
        .route("/api/health", get(|| async { Json(json!(ctx().scanner.health())) }))
        .route("/api/health/{port}", get(health_one))
        .route("/api/kill/{pid}", post(kill))
        .route("/api/restart/{pid}", post(restart))
        .route("/api/start-server", post(start_server))
        .route("/api/open-terminal", post(open_terminal))
        .route("/api/app-icon/{pid}", get(app_icon))
        .route("/api/bundle-icon/{id}", get(bundle_icon))
        .route("/api/dupe-thumb/{id}", get(dupe_thumb))
        .route("/api/file-thumb", get(file_thumb))
        .route("/api/compress-frame/{name}/{which}", get(compress_frame))
        .route("/api/machines/{id}/picture", get(picture))
        .route("/api/sources/{id}/open-in-terminal", post(open_in_terminal))
        .route("/api/sources/{id}/{action}", post(source_action))
        .route("/api/orb", get(|| async { Json(crate::orb::status(ctx())) }))
        .route("/api/orb/preview", post(|b: Bytes| async move { crate::orb::preview(ctx(), &body(&b)).await.map(Json) }))
        .route("/api/orb/ask", post(|b: Bytes| async move { crate::orb::ask(body(&b)).await }))
        .route("/api/logs/{pid}", get(logs))
        .route("/api/phone/{pid}/{port}", get(phone))
        .route("/api/editors", get(|| async { Json(json!(if ctx().demo { vec!["Visual Studio Code".to_string(), "Cursor".into()] } else { installed_editors() })) }))
        .route("/api/open-editor", post(open_editor))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/favorites/{port}", post(add_favorite).delete(remove_favorite))
        .route("/api/history", delete(clear_history))
        .route("/api/history/{port}", delete(forget_history))
        .route("/api/runtimes", get(runtimes))
        .fallback(static_assets(ctx().res.join("public")))
        .layer(axum::extract::DefaultBodyLimit::max(1 << 20)) // machine pictures arrive as small data URLs
        .layer(middleware::from_fn(guard))
}

/// Taken before anything starts, so the window never loads whatever else answers on the port
/// Retries for 2s: on "Restart to update" the old copy may still be letting go of it
pub fn bind() -> std::io::Result<std::net::TcpListener> {
    let mut tries = 0;
    let l = loop {
        match std::net::TcpListener::bind(("127.0.0.1", port())) {
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && tries < 20 => { tries += 1; std::thread::sleep(std::time::Duration::from_millis(100)); }
            r => break r?,
        }
    };
    l.set_nonblocking(true)?;
    Ok(l)
}

pub async fn serve(l: std::net::TcpListener) {
    let Ok(listener) = tokio::net::TcpListener::from_std(l) else { return };
    let _ = axum::serve(listener, router()).await;
}

/// The window, just unlocked, shows the key once and gets it back as a cookie
async fn enter(Path(k): Path<String>) -> Response {
    if !crate::auth::valid(&k) { return Redirect::to("/lock").into_response(); }
    let mut response = Redirect::to("/").into_response();
    for cookie in [crate::auth::cookie(&k), crate::migration::expired_cookie(port())] {
        response.headers_mut().append(header::SET_COOKIE, cookie.parse().unwrap());
    }
    response
}

// ── static files ─────────────────────────────────────────────────────
fn mime(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8", "js" => "text/javascript; charset=utf-8", "css" => "text/css; charset=utf-8",
        "json" => "application/json", "svg" => "image/svg+xml", "png" => "image/png", "ico" => "image/x-icon",
        "woff2" => "font/woff2", "woff" => "font/woff", "map" => "application/json", _ => "application/octet-stream",
    }
}

/// A file; a big one may ship only gzipped (file.gz) and is sent as such
async fn file(path: std::path::PathBuf) -> Response {
    read_file(path, None).await
}

async fn read_file(path: std::path::PathBuf, root: Option<&std::path::Path>) -> Response {
    let read = |candidate: std::path::PathBuf| async move {
        let resolved = if let Some(root) = root {
            let resolved = tokio::fs::canonicalize(candidate).await.ok()?;
            if !resolved.starts_with(root) { return None; }
            resolved
        } else { candidate };
        tokio::fs::read(resolved).await.ok()
    };
    let (bytes, gz) = if let Some(bytes) = read(path.clone()).await {
        (bytes, false)
    } else if let Some(bytes) = read(format!("{}.gz", path.display()).into()).await {
        (bytes, true)
    } else { return StatusCode::NOT_FOUND.into_response() };
    #[cfg(not(target_os = "macos"))]
    let bytes = crate::other::page::rewrite(&path, bytes);
    let mut r = Response::new(Body::from(bytes));
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime(&path)));
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if gz { r.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip")); }
    r
}

fn static_assets(root: std::path::PathBuf) -> axum::routing::MethodRouter {
    let resolved = root.canonicalize().map_err(|error| {
        eprintln!("Couldn't resolve static root {}: {error}. Retrying on requests.", root.display());
        root
    });
    get(move |req| {
        let root = resolved.clone();
        async move {
            let root = match root {
                Ok(path) => Some(path),
                Err(path) => tokio::fs::canonicalize(path).await.ok(),
            };
            static_file(root, req).await
        }
    })
}

async fn static_file(root: Option<std::path::PathBuf>, req: Request) -> Response {
    let p = percent_decode(req.uri().path().strip_prefix('/').unwrap_or(req.uri().path()));
    if std::path::Path::new(&p).is_absolute() || p.split('/').any(|s| s.starts_with('.')) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(root) = root else { return StatusCode::NOT_FOUND.into_response() };
    let mut path = root.join(&p);
    if p.is_empty() || p.ends_with('/') { path = path.join("index.html"); }
    read_file(path, Some(&root)).await
}

#[cfg(unix)]
#[cfg(test)]
#[tokio::test]
async fn static_fallback_confines_plain_and_compressed_assets() {
    use tower::ServiceExt;
    let fixture = tempfile::Builder::new().prefix("hunt-assets-").tempdir().unwrap();
    let public = fixture.path().join("public");
    std::fs::create_dir(&public).unwrap();
    let outside = fixture.path().join("outside");
    std::fs::write(&outside, b"private").unwrap();
    for name in ["link", "linked.gz"] {
        std::os::unix::fs::symlink(&outside, public.join(name)).unwrap();
    }
    std::fs::write(public.join("bundle.js.gz"), b"packed").unwrap();
    let app = Router::new().fallback(static_assets(public));
    for uri in ["/../outside".into(), "/%2e%2e/outside".into(), format!("/{outside}", outside = outside.display()),
                format!("/{}", outside.display().to_string().replace('/', "%2F")), "/..%2Foutside".into(),
                "/link".into(), "/linked".into()] {
        let response = app.clone().oneshot(Request::builder().uri(&uri).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
    }
    let response = app.oneshot(Request::builder().uri("/bundle.js").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
}

#[cfg(unix)]
#[cfg(test)]
#[tokio::test]
async fn static_root_is_resolved_at_router_build() {
    use tower::ServiceExt;
    let fixture = tempfile::tempdir().unwrap();
    let public = fixture.path().join("public");
    let link = fixture.path().join("current");
    std::fs::create_dir(&public).unwrap();
    std::fs::write(public.join("asset"), "bundled").unwrap();
    std::os::unix::fs::symlink(public, &link).unwrap();
    let app = Router::new().fallback(static_assets(link.clone()));
    std::fs::remove_file(link).unwrap();
    let response = app.oneshot(Request::builder().uri("/asset").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[cfg(test)]
#[tokio::test]
async fn round3_late_static_root_becomes_available() {
    use tower::ServiceExt;
    let fixture = tempfile::tempdir().unwrap();
    let public = fixture.path().join("public");
    let app = Router::new().fallback(static_assets(public.clone()));
    let request = || Request::builder().uri("/asset").body(Body::empty()).unwrap();
    assert_eq!(app.clone().oneshot(request()).await.unwrap().status(), StatusCode::NOT_FOUND);
    std::fs::create_dir(&public).unwrap();
    std::fs::write(public.join("asset"), "available").unwrap();
    assert_eq!(app.oneshot(request()).await.unwrap().status(), StatusCode::OK);
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) { out.push(v); i += 3; continue; }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// Render the saved appearance on the root element before the browser loads CSS.
async fn appearance_page(path: &str) -> Response {
    let Ok(html) = tokio::fs::read_to_string(ctx().res.join(path)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    #[cfg(not(target_os = "macos"))]
    let html = crate::other::page::html(path, &html);
    let settings = ctx().settings.get();
    let html = render_appearance(&html, &settings);
    ([(header::CACHE_CONTROL, "no-store")], axum::response::Html(html)).into_response()
}

fn render_appearance(template: &str, settings: &serde_json::Value) -> String {
    // Settings validates both values on load and update.
    let theme = settings["theme"].as_str().unwrap_or("dark");
    let palette = settings["palette"].as_str().unwrap_or("hunt");
    template.replacen("{{appearance}}", &format!(r#"data-theme="{theme}" data-palette="{palette}""#), 1)
}

/// "/" is the page, or the WebSocket the page opens on the same address
async fn root(req: Request) -> Response {
    let (mut parts, _) = req.into_parts();
    match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(ws) => ws.on_upgrade(socket),
        Err(_) => appearance_page("public/index.html").await,
    }
}

// ── ports ────────────────────────────────────────────────────────────
async fn ports() -> Json<Value> {
    let c = ctx();
    if c.ports().is_empty() && c.table().is_empty() { c.scan().await; }
    Json(c.payload())
}

async fn health_one(Path(port): Path<String>) -> R {
    let port: u16 = port.parse().ok().filter(|p| *p > 0).ok_or_else(|| ApiErr::bad("Invalid port"))?;
    Ok(Json(json!({ "port": port, "status": crate::ports::check_health(port).await })))
}

fn pid_param(pid: &str) -> Result<i32, ApiErr> {
    pid_of(&json!(pid)).ok_or_else(|| ApiErr::bad("Invalid PID"))
}

#[derive(serde::Deserialize)]
struct Selection { started: Option<i64> }

fn signal_port(c: &crate::state::Ctx, pid: &str, selection: Selection, sig: i32,
    signal: impl FnOnce(i32, Option<i64>, i32) -> Result<(), ApiErr>) -> Result<(), ApiErr> {
    if c.demo {
        c.demo_data.signal(pid, sig)?;
        c.sources.poke("home");
        c.poke_ports();
        return Ok(());
    }
    let pid = pid_param(pid)?;
    let started = selection.started.or_else(|| {
        c.ports().iter().find(|row| pid_of(&row["pid"]) == Some(pid))?["startedAt"].as_i64()
    });
    signal(pid, started, sig)
}

async fn kill(Path(pid): Path<String>, axum::extract::Query(selection): axum::extract::Query<Selection>) -> R {
    signal_port(ctx(), &pid, selection, libc::SIGTERM, crate::procs::signal_selected)?;
    tokio::spawn(async { tokio::time::sleep(std::time::Duration::from_millis(150)).await; ctx().poke_ports(); });
    Ok(Json(json!({ "success": true, "pid": pid, "message": format!("Process {pid} killed") })))
}

async fn restart(Path(pid): Path<String>, axum::extract::Query(selection): axum::extract::Query<Selection>) -> R {
    signal_port(ctx(), &pid, selection, libc::SIGHUP, crate::procs::signal_selected)?;
    Ok(Json(json!({ "success": true, "pid": pid, "message": format!("SIGHUP sent to {pid}") })))
}

fn dir_param(b: &Value) -> Result<String, ApiErr> {
    let dir = b.str_of("path");
    if !dir.starts_with('/') { return Err(ApiErr::bad("Invalid path")); }
    if !std::path::Path::new(dir).exists() { return Err(ApiErr::gone("Directory not found")); }
    Ok(dir.to_string())
}

/// Terminal.app runs this command in a new window; it rides as an argument, never as script text
pub async fn in_terminal_app(cmd: &str) -> bool {
    if !typeable(cmd) { return false; }
    run("/usr/bin/osascript", &["-e", "on run argv", "-e", "tell application \"Terminal\"", "-e", "activate", "-e", "do script (item 1 of argv)", "-e", "end tell", "-e", "end run", cmd], secs(15)).await.code == 0
}

/// Terminal types the command, so a Ctrl-C or Ctrl-U in a folder's name would act before its quotes
/// count. A line break is only text inside them.
fn typeable(cmd: &str) -> bool { !cmd.chars().any(|c| c.is_control() && c != '\n') }

async fn start_server(b: Bytes) -> R {
    if ctx().demo {
        ctx().demo_data.start(body(&b).str_of("path"))?;
        ctx().poke_ports();
        return Ok(Json(json!({ "success": true, "command": "npm run dev" })));
    }
    let dir = dir_param(&body(&b))?;
    let pkg: Value = std::fs::read_to_string(std::path::Path::new(&dir).join("package.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let cmd = if pkg["scripts"]["dev"].is_string() { "npm run dev" } else { "npm start" };
    if !in_terminal_app(&format!("cd {} && {cmd}", shq(&dir))).await { return Err(ApiErr::new(500, "Failed to start server")); }
    Ok(Json(json!({ "success": true, "command": cmd })))
}

async fn open_terminal(b: Bytes) -> R {
    let dir = dir_param(&body(&b))?;
    if run("/usr/bin/open", &["-a", "Terminal", &dir], secs(10)).await.code != 0 { return Err(ApiErr::new(500, "Failed to open terminal")); }
    Ok(Json(json!({ "success": true })))
}

// ── sources ──────────────────────────────────────────────────────────
async fn source_action(Path((id, action)): Path<(String, String)>, b: Bytes) -> Response {
    let c = ctx();
    let params = if b.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&b).unwrap_or(Value::Null)
    };
    match c.sources.action(c, &id, &action, &params).await {
        Ok(mut v) => {
            if !v.is_object() { v = json!({}); }
            let mut out = json!({ "ok": true });
            for (k, x) in v.as_object().unwrap() { out[k] = x.clone(); }
            Json(out).into_response()
        }
        Err(e) => e.into_response(),
    }
}

/// The command a source would run inside Hunt, in a new Terminal window instead
async fn open_in_terminal(Path(id): Path<String>, b: Bytes) -> R {
    let c = ctx();
    let spec = c.sources.terminal(c, &id, &body(&b)).await?.ok_or_else(|| ApiErr::gone("Nothing to open"))?;
    let cmd = std::iter::once(&spec.file).chain(&spec.args).map(|s| shq(s)).collect::<Vec<_>>().join(" ");
    if !in_terminal_app(&cmd).await { return Err(ApiErr::new(500, "Failed to open Terminal")); }
    Ok(Json(json!({ "ok": true })))
}

async fn app_icon(Path(pid): Path<String>) -> Response {
    let c = ctx();
    match c.sources.apps.icon(c, &pid).await {
        Some(f) => { let mut r = file(f).await; r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("max-age=86400")); r }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// a Ports row on your phone: its LAN URL and QR, or why it can't be reached
async fn phone(Path((pid, port)): Path<(String, u16)>) -> Response {
    // one process on 127.0.0.1:3000 and another on *:3000 can both be listed: the row's own
    match ctx().ports().into_iter().find(|p| p["port"] == port && p["pid"] == pid.as_str()) {
        Some(p) => Json(crate::phone::info(&p, || if ctx().demo { Some("192.168.1.20".into()) } else { crate::phone::lan_ip() })).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// an installed app's icon, by its id in the Storage → Apps listing
async fn bundle_icon(Path(id): Path<String>) -> Response {
    let src = ctx().sources.storage.app_icon(&id);
    match match src { Some(s) => crate::sources::apps::png_icon(&s).await, None => None } {
        Some(f) => { let mut r = file(f).await; r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("max-age=86400")); r }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn dupe_thumb(Path(id): Path<String>) -> Response {
    let src = ctx().sources.storage.dupe_file(&id);
    match match src { Some(s) => crate::sources::dupes::thumb(&s, 240).await, None => None } {
        Some(f) => file(f).await,
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// A picture of a file on Storage's largest files list, and of nothing else on disk
async fn file_thumb(axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    // Quick Look is a process per picture: a few at a time, however fast the list scrolls
    static LIST: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
    // the picked file's own turn: it doesn't wait for the list
    static PICKED: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let (c, path, big) = (ctx(), q.get("path").map_or("", |p| p), q.contains_key("big"));
    // Quick Look hangs on these until it's stopped, holding everyone up
    if crate::walk::foreign(path) { return StatusCode::NOT_FOUND.into_response(); }
    let _turn = if big { &PICKED } else { &LIST }.acquire().await;
    let Some(path) = c.sources.storage.listed_file(c, path).await else { return StatusCode::NOT_FOUND.into_response() };
    match crate::sources::dupes::thumb(&path, if big { 800 } else { 120 }).await { Some(f) => file(f).await, None => StatusCode::NOT_FOUND.into_response() }
}

async fn compress_frame(Path((name, which)): Path<(String, String)>) -> Response {
    match ctx().sources.storage.frame(ctx(), &name, &which) { Some(f) => file(f).await, None => StatusCode::NOT_FOUND.into_response() }
}

async fn picture(Path(id): Path<String>) -> Response {
    match ctx().sources.machines.picture_path(&id) { Some(f) => file(f).await, None => StatusCode::NOT_FOUND.into_response() }
}

// ── logs ─────────────────────────────────────────────────────────────
/// stdout/stderr of a process when they go to files (agents' background tasks do).
/// Terminal-attached processes only report their tty: their output isn't readable from outside.
async fn logs(Path(pid): Path<String>) -> R {
    let n = pid_param(&pid)?;
    // in tmux the output is the pane itself
    let pane = ctx().ports().into_iter().find(|p| p["pid"] == json!(pid) && p["tmux"].is_object()).map(|p| p["tmux"]["target"].as_str().unwrap_or("").to_string());
    if let Some(target) = pane {
        let tmux = find_bin("tmux").unwrap_or_else(|| "tmux".into());
        let o = run(&tmux, &["capture-pane", "-p", "-J", "-S", "-500", "-t", &format!("={target}")], secs(5)).await;
        if o.code != 0 { return Ok(Json(json!({ "pid": pid, "logs": [], "tty": null }))); }
        return Ok(Json(json!({ "pid": pid, "logs": [{ "file": format!("tmux pane {target}"), "text": format!("{}\n", o.stdout.trim_end_matches('\n')) }] })));
    }
    let fds = crate::fds::describe(n, &[1, 2]);
    let mut files: Vec<String> = vec![];
    for f in &fds { if f.kind == "REG" { if let Some(p) = &f.path { if p.starts_with('/') && !files.contains(p) { files.push(p.clone()); } } } }
    #[cfg(target_os = "macos")]
    let tty = fds.iter().find(|f| f.kind == "CHR" && f.path.as_deref().is_some_and(|p| p.starts_with("/dev/tty"))).and_then(|f| f.path.clone());
    #[cfg(not(target_os = "macos"))]
    let tty = fds.iter().find(|f| f.kind == "CHR" && f.path.as_deref().is_some_and(|p| p.starts_with("/dev/pts/"))).and_then(|f| f.path.clone());
    const MAX: u64 = 64 * 1024;
    let logs: Vec<Value> = files.iter().map(|f| match tail(f, MAX) {
        Ok((size, text)) => json!({ "file": f, "size": size, "text": text }),
        Err(e) => json!({ "file": f, "error": e.to_string() }),
    }).collect();
    let piped = files.is_empty() && tty.is_none() && fds.iter().any(|f| f.kind == "PIPE");
    Ok(Json(json!({ "pid": pid, "logs": logs, "tty": tty, "piped": piped })))
}

/// The last `max` bytes of a file
pub fn tail(path: &str, max: u64) -> std::io::Result<(u64, String)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let len = size.min(max);
    f.seek(SeekFrom::Start(size - len))?;
    let mut buf = Vec::with_capacity(len as usize);
    f.take(len).read_to_end(&mut buf)?;
    Ok((size, String::from_utf8_lossy(&buf).into_owned()))
}

// ── editors ──────────────────────────────────────────────────────────
const EDITORS: &[&str] = &["Cursor", "Visual Studio Code", "Zed", "Windsurf", "Sublime Text", "WebStorm", "OpenCode"];

fn installed_editors() -> Vec<String> {
    let dirs = [std::path::PathBuf::from("/Applications"), crate::util::home().join("Applications")];
    EDITORS.iter().filter(|e| dirs.iter().any(|d| d.join(format!("{e}.app")).exists())).map(|e| e.to_string()).collect()
}

async fn open_editor(b: Bytes) -> R {
    let dir = body(&b).str_of("path").to_string();
    if !dir.starts_with('/') || !std::path::Path::new(&dir).exists() { return Err(ApiErr::bad("Invalid path")); }
    let installed = installed_editors();
    let wanted = ctx().settings.get()["editor"].as_str().unwrap_or("").to_string();
    let editor = if installed.contains(&wanted) { wanted } else { installed.first().cloned().ok_or_else(|| ApiErr::gone("No supported editor installed"))? };
    if run("/usr/bin/open", &["-a", &editor, &dir], secs(10)).await.code != 0 { return Err(ApiErr::new(500, format!("Failed to open {editor}"))); }
    Ok(Json(json!({ "success": true, "editor": editor })))
}

// ── settings, favorites, history ─────────────────────────────────────
async fn get_settings() -> Json<Value> {
    let mut s = ctx().settings.get();
    if !ctx().demo && s["reviewedUpgrade"] != true && ctx().data.join(crate::migration::UPGRADE_MARKER).is_file() {
        s["renamedFromDevDock"] = json!(true);
        s["upgradeNeedsFda"] = json!(!crate::sources::storage::full_disk_access());
    }
    s["migrationWarnings"] = json!(crate::migration::warnings());
    s["migrationRecovery"] = json!(crate::migration::RECOVERY.load(std::sync::atomic::Ordering::SeqCst));
    s["home"] = json!(crate::util::home()); // for ~ paths, never persisted
    if ctx().demo { s["onboarded"] = json!(true); } // the demo tour starts on the dashboard
    Json(s)
}

async fn put_settings(b: Bytes) -> Json<Value> {
    let c = ctx();
    let before = c.settings.get()["hiddenTabs"].clone();
    let updated = c.settings.patch(&body(&b));
    c.poke_ports();
    c.sources.poke("agents"); // turning agents on or off shows right away
    if updated["hiddenTabs"] != before { for id in crate::sources::TAB_GATED { c.sources.poke(id); } crate::app::refresh_menu(); } // a tab turned back on polls again
    Json(updated)
}

fn port_param(p: &str) -> Result<u64, ApiErr> { p.parse::<u64>().ok().filter(|x| *x > 0).ok_or_else(|| ApiErr::bad("Invalid port")) }

async fn add_favorite(Path(port): Path<String>) -> R {
    let port = port_param(&port)?;
    let s = ctx().settings.update(|s| {
        let mut f = s["favorites"].as_array().cloned().unwrap_or_default();
        if !f.contains(&json!(port)) { f.push(json!(port)); }
        s["favorites"] = json!(f);
    });
    ctx().poke_ports();
    Ok(Json(json!({ "favorites": s["favorites"] })))
}

async fn remove_favorite(Path(port): Path<String>) -> R {
    let port = port_param(&port)?;
    let s = ctx().settings.update(|s| {
        let f: Vec<Value> = s["favorites"].as_array().cloned().unwrap_or_default().into_iter().filter(|x| *x != json!(port)).collect();
        s["favorites"] = json!(f);
    });
    ctx().poke_ports();
    Ok(Json(json!({ "favorites": s["favorites"] })))
}

async fn clear_history() -> Json<Value> {
    ctx().settings.update(|s| s["history"] = json!([]));
    ctx().scanner.history_cleared();
    ctx().broadcast_ports(true);
    Json(json!({ "success": true }))
}

#[derive(serde::Deserialize)]
struct Folder { path: String }

/// One row of History: a port and the folder it ran from ("" for none)
async fn forget_history(Path(port): Path<String>, axum::extract::Query(at): axum::extract::Query<Folder>) -> R {
    let port = port_param(&port)?;
    ctx().settings.update(|s| forget(s, port, &at.path));
    ctx().scanner.history_cleared();
    ctx().broadcast_ports(true);
    Ok(Json(json!({ "success": true })))
}

fn forget(settings: &mut Value, port: u64, path: &str) {
    if let Some(h) = settings["history"].as_array_mut() { h.retain(|x| x["port"] != json!(port) || x.str_of("scriptPath") != path); }
}

async fn runtimes() -> Json<Value> {
    let m: serde_json::Map<String, Value> = crate::settings::RUNTIMES.iter()
        .map(|r| (r.key.to_string(), json!({ "name": r.name, "color": r.color, "icon": r.icon, "commands": r.commands }))).collect();
    Json(Value::Object(m))
}

// ── the page's WebSocket: pushes, and terminals inside Hunt ───────
async fn socket(ws: WebSocket) {
    use futures_util::{SinkExt, StreamExt};
    let c = ctx();
    let (mut tx, mut rx) = ws.split();
    let (out, mut outq) = tokio::sync::mpsc::unbounded_channel::<String>();
    let mut sub = c.hub.subscribe();
    let mut revoked = crate::auth::revoked();
    if crate::auth::current().is_none() { return; } // locked between the check and here
    let mut page = c.hub.connect();
    if c.hub.clients() == 1 { c.scanner.reprobe(&c.live(), true); } // health went unchecked while nobody looked
    // what's known right now, so the page doesn't wait for a change
    if !c.ports().is_empty() || !c.table().is_empty() { let mut p = c.payload(); p["type"] = json!("ports"); let _ = out.send(p.to_string()); }
    for m in c.sources.latest() { let _ = out.send(m.to_string()); }
    let mut u = crate::update::payload();
    u["type"] = json!("update");
    let _ = out.send(u.to_string());
    let writer = tokio::spawn(async move {
        loop {
            let msg = tokio::select! {
                m = outq.recv() => match m { Some(m) => m, None => break },
                m = sub.recv() => match m {
                    Ok(m) => m.to_string(),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
            };
            if tx.send(Message::Text(msg.into())).await.is_err() { break; }
        }
    });
    let mut term: Option<crate::term::Term> = None;
    loop {
        let m = tokio::select! {
            m = rx.next() => match m { Some(Ok(m)) => m, _ => break },
            _ = revoked.changed() => break, // locked: the page goes, and so does this
        };
        let Message::Text(t) = m else { continue };
        let Ok(m) = serde_json::from_str::<Value>(&t) else { continue };
        match m.str_of("type") {
            "term-open" if m["source"].is_string() => { term.take(); term = crate::term::open(c, &m, out.clone()).await; }
            "term-in" => if let (Some(t), Some(d)) = (&term, m["data"].as_str()) { t.write(d); },
            "term-resize" => if let Some(t) = &term { t.resize(m["cols"].as_u64().unwrap_or(80) as u16, m["rows"].as_u64().unwrap_or(24) as u16); },
            "term-close" => { term.take(); }
            "hidden" => page.hidden(m["hidden"].as_bool()),
            _ => {}
        }
    }
    drop(term);
    writer.abort();
}

#[cfg(test)]
mod tests {
    #[test]
    fn both_pages_render_each_saved_appearance_on_html() {
        for template in [include_str!("../../public/index.html"), include_str!("../../views/history.html")] {
            for theme in ["dark", "light", "system"] {
                for palette in ["hunt", "clay"] {
                    let html = super::render_appearance(template, &serde_json::json!({ "theme": theme, "palette": palette }));
                    let (_, root) = html.split_once("<html ").unwrap();
                    let (attrs, _) = root.split_once('>').unwrap();
                    assert!(attrs.contains(&format!(r#"data-theme="{theme}""#)));
                    assert!(attrs.contains(&format!(r#"data-palette="{palette}""#)));
                    assert!(!html.contains("{{appearance}}"));
                }
            }
        }
    }

    use super::*;
    #[test]
    fn only_this_page() {
        let h = |host: &str, origin: Option<&str>| {
            let mut m = HeaderMap::new();
            m.insert(header::HOST, host.parse().unwrap());
            if let Some(o) = origin { m.insert(header::ORIGIN, o.parse().unwrap()); }
            own(&m)
        };
        assert!(h("localhost:4003", None));
        assert!(h("127.0.0.1:4003", Some("http://localhost:4003")));
        assert!(!h("evil.com:4003", None)); // DNS rebinding
        assert!(!h("localhost:4003", Some("https://evil.com")));
        assert!(!h("localhost:4003", Some("http://localhost:4003.evil.com")));
    }
    #[test]
    fn only_text_is_typed_into_terminal() {
        assert!(typeable("cd '/tmp/é dir; x' && npm run dev"));
        assert!(typeable("/bin/sh -c 'one\ntwo'"));
        for c in ['\u{3}', '\u{15}', '\u{4}', '\u{1b}', '\r', '\t', '\u{7f}'] { assert!(!typeable(&format!("cd '/tmp/x{c}\ntouch y'")), "{c:?}"); }
    }
    #[test]
    fn decodes_paths() {
        assert_eq!(percent_decode("vendor/xterm/x%20y.js"), "vendor/xterm/x y.js");
        assert_eq!(percent_decode("a%2"), "a%2");
    }
    #[test]
    fn forgetting_a_port_keeps_its_other_folders() {
        let mut s = json!({ "history": [{ "port": 3000, "scriptPath": "/shop" }, { "port": 3000, "scriptPath": "/blog" }, { "port": 3000, "scriptPath": null }] });
        super::forget(&mut s, 3000, "/blog");
        super::forget(&mut s, 3000, "");
        assert_eq!(s["history"], json!([{ "port": 3000, "scriptPath": "/shop" }]));
    }
}

#[cfg(test)]
#[tokio::test]
async fn demo_kill_removes_the_port_without_signaling() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = crate::state::test_ctx(dir.path());
    c.demo = true;
    let signal = |_, _, _| panic!("demo called the system signal path");
    let selected = || Selection { started: None };
    c.scan().await;
    assert!(c.ports().iter().any(|p| p["pid"] == "41388"));
    signal_port(&c, "41388", selected(), libc::SIGTERM, signal).unwrap();
    c.scan().await;
    assert!(!c.ports().iter().any(|p| p["port"] == 3000));
    assert!(signal_port(&c, "41388", selected(), libc::SIGTERM, signal).is_err());
    assert!(signal_port(&c, &i32::MAX.to_string(), selected(), libc::SIGTERM, signal).is_err());
}
