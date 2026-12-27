//! Hunt in the desktop around it: the tray icon and notifications, both over the session's D-Bus.
//! A tray is not a given: stock GNOME has none, a bare window manager neither. The icon is offered to
//! whatever there is, and closing the window only keeps Hunt running when a tray shows that icon now.
//! When that tray goes away later, the window comes back.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager};
use zbus::blocking::{connection::Builder, Connection, Proxy};
use zbus::proxy::MethodFlags;
use zbus::zvariant::Value;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";

fn bus() -> zbus::Result<Connection> { Builder::session()?.method_timeout(Duration::from_secs(1)).build() }

// ── an AppImage's own environment ────────────────────────────────────
/// An AppImage points the loader, GTK and Python at the libraries it carries. Hunt's web view needs that;
/// what Hunt starts (tmux, your browser, an app opened again) must run with the system's
fn undo(vars: impl Iterator<Item = (String, String)>, appdir: Option<&str>) -> Vec<(String, Option<String>)> {
    let Some(dir) = appdir else { return vec![] };
    vars.filter_map(|(k, v)| {
        // the runtime's own, and settings its start scripts make without a path in them
        if k.starts_with("APPIMAGE") || matches!(k.as_str(), "APPDIR" | "ARGV0" | "OWD" | "GDK_BACKEND" | "GTK_THEME" | "PYTHONDONTWRITEBYTECODE") { return Some((k, None)); }
        let carried = |p: &str| Path::new(p).starts_with(dir);
        if !v.split(':').any(carried) { return None; }
        let rest: Vec<&str> = v.split(':').filter(|p| !p.is_empty() && !carried(p)).collect();
        Some((k, (!rest.is_empty()).then(|| rest.join(":"))))
    }).collect()
}

/// APPDIR, when this program is the one inside it. Anyone may set that variable to a folder of their own
fn unpacked(appdir: Option<String>, exe: &Path) -> Option<String> {
    appdir.filter(|d| Path::new(d).canonicalize().is_ok_and(|d| exe.parent() == Some(&d.join("usr/bin"))))
}
fn appdir() -> Option<&'static str> {
    static DIR: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| unpacked(std::env::var("APPDIR").ok(), &std::env::current_exe().ok()?)).as_deref()
}

/// A folder the AppImage brings: gone when Hunt quits, and then anyone may make one there
pub fn carried(path: &str) -> bool { appdir().is_some_and(|d| Path::new(path).starts_with(d)) }

/// `std::process::Command` for a program that isn't Hunt's
pub struct Command;
impl Command {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command { let mut c = std::process::Command::new(program); clean(&mut c); c }
}

/// What to change in the environment of a program that isn't Hunt's: nothing unless Hunt runs from an AppImage
pub fn outside() -> &'static [(String, Option<String>)] {
    static VARS: std::sync::OnceLock<Vec<(String, Option<String>)>> = std::sync::OnceLock::new();
    VARS.get_or_init(|| undo(std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))), appdir()))
}

pub fn clean(cmd: &mut std::process::Command) -> &mut std::process::Command {
    for (k, v) in outside() { match v { Some(v) => cmd.env(k, v), None => cmd.env_remove(k) }; }
    cmd
}

// ── a system without certificates ────────────────────────────────────
pub const NO_CERTIFICATES: &str = "This computer has no web certificates, so Hunt can't reach the internet safely. Install ca-certificates, then open Hunt again.";
static BARE: AtomicBool = AtomicBool::new(false);
pub fn no_certificates() -> bool { BARE.load(Ordering::SeqCst) }

/// A client for the web. With no certificates to trust Hunt still runs, and every https address is refused
pub fn web(client: impl Fn() -> reqwest::ClientBuilder) -> reqwest::Client {
    client().build().unwrap_or_else(|_| {
        if !BARE.swap(true, Ordering::SeqCst) { eprintln!("{NO_CERTIFICATES}"); }
        client().tls_certs_only([]).build().expect("client without certificates")
    })
}

// ── its files, while a package replaces them ─────────────────────────
/// The page and the agent's installer as they were when Hunt started: a package upgraded or removed
/// under a running Hunt would give it another version's files, or none
struct Kept { at: Vec<PathBuf>, files: HashMap<PathBuf, Vec<u8>> }
static KEPT: std::sync::OnceLock<Kept> = std::sync::OnceLock::new();

impl Kept {
    fn of(res: &Path) -> Kept {
        fn all(dir: &Path, res: &Path, files: &mut HashMap<PathBuf, Vec<u8>>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if e.file_type().is_ok_and(|t| t.is_dir()) { all(&p, res, files); }
                else if let (Ok(b), Ok(name)) = (std::fs::read(&p), p.strip_prefix(res)) { files.insert(name.into(), b); }
            }
        }
        let mut files = HashMap::new();
        for d in ["public", "views", "agent"] { all(&res.join(d), res, &mut files); }
        Kept { at: std::iter::once(res.to_path_buf()).chain(res.canonicalize()).collect(), files }
    }
    fn get(&self, p: &Path) -> Option<&Vec<u8>> { self.at.iter().find_map(|r| self.files.get(p.strip_prefix(r).ok()?)) }
}

pub fn keep(res: &Path) { let _ = KEPT.set(Kept::of(res)); }
pub fn kept(p: &Path) -> Option<Vec<u8>> { KEPT.get()?.get(p).cloned() }

// ── tray ─────────────────────────────────────────────────────────────
/// The library that draws it is loaded as it's needed, and Hunt would end without it
fn library() -> bool {
    ["libayatana-appindicator3.so.1", "libappindicator3.so.1"].iter().any(|n| {
        let n = std::ffi::CString::new(*n).unwrap();
        !unsafe { libc::dlopen(n.as_ptr(), libc::RTLD_LAZY) }.is_null()
    })
}

fn listeners(n: usize) -> String { format!("Hunt: {n} listener{}", if n == 1 { "" } else { "s" }) }

/// `show` is for someone who asks for the window, `appear` for when Hunt opens it by itself
pub fn tray(app: &AppHandle, show: fn(&AppHandle), appear: fn(&AppHandle)) -> tauri::Result<()> {
    if !library() { return Ok(()); }
    let Some(icon) = app.default_window_icon().cloned() else { return Ok(()) };
    let count = MenuItem::with_id(app, "count", listeners(0), false, None::<&str>)?;
    let menu = Menu::with_items(app, &[
        &count, &PredefinedMenuItem::separator(app)?,
        &MenuItem::with_id(app, "show", "Show Dashboard", true, None::<&str>)?, &PredefinedMenuItem::separator(app)?,
        &MenuItem::with_id(app, "quit", "Quit Hunt", true, None::<&str>)?,
    ])?;
    TrayIconBuilder::with_id("tray").icon(icon).menu(&menu).tooltip("Hunt").on_menu_event(move |app, e| match e.id().as_ref() {
        "show" => show(app),
        "quit" => app.exit(0),
        _ => {}
    }).build(app)?;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let (mut last, mut lost) = (0, 0);
        loop {
            let n = crate::state::ctx().ports().len();
            if n != last { last = n; let _ = count.set_text(listeners(n)); }
            // closed to a tray that's gone: the way back is the window. A panel that starts again gets some seconds first
            let away = app.get_webview_window("main").is_none() && tokio::task::spawn_blocking(|| !in_tray() && !locked()).await.unwrap_or(false);
            lost = if away { lost + 1 } else { 0 };
            if lost == 3 { appear(&app); }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
    Ok(())
}

/// ":1.42/org/ayatana/NotificationItem/x", or ":1.42@/StatusNotifierItem": the program that owns it
fn owner(item: &str) -> &str { item.split(['/', '@']).next().unwrap_or(item) }

/// A tray is running and shows Hunt's icon
pub fn in_tray() -> bool {
    let look = || -> zbus::Result<bool> {
        let c = bus()?;
        let tray = Proxy::new(&c, WATCHER, "/StatusNotifierWatcher", WATCHER)?;
        if !tray.get_property::<bool>("IsStatusNotifierHostRegistered")? { return Ok(false); }
        let dbus = Proxy::new(&c, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus")?;
        let pid = |name: &str| dbus.call::<_, _, u32>("GetConnectionUnixProcessID", &(name,));
        // Plasma's list is kept by kded, which says there's a tray even without one. A tray has a name of its own there
        if std::fs::read_to_string(format!("/proc/{}/comm", pid(WATCHER)?)).is_ok_and(|n| n.starts_with("kded"))
            && !dbus.call::<_, _, Vec<String>>("ListNames", &())?.iter().any(|n| n.starts_with("org.kde.StatusNotifierHost")) { return Ok(false); }
        Ok(tray.get_property::<Vec<String>>("RegisteredStatusNotifierItems")?.iter().any(|i| pid(owner(i)).is_ok_and(|p| p == std::process::id())))
    };
    look().unwrap_or(false)
}

/// GNOME takes extensions away, its tray among them, while the screen is locked or only blank after a while
fn locked() -> bool {
    // the shell's own name first. The other is a helper's, which nothing here should start
    let blank = |name: &str| Proxy::new(&bus()?, name, "/org/gnome/ScreenSaver", "org.gnome.ScreenSaver")?.call_with_flags::<_, _, bool>("GetActive", MethodFlags::NoAutoStart.into(), &());
    if ["org.gnome.Shell.ScreenShield", "org.gnome.ScreenSaver"].iter().any(|n| blank(n).ok().flatten() == Some(true)) { return true; }
    let ask = || Proxy::new(&Builder::system()?.method_timeout(Duration::from_secs(1)).build()?, "org.freedesktop.login1", "/org/freedesktop/login1/session/auto", "org.freedesktop.login1.Session")?.get_property::<bool>("LockedHint");
    ask().unwrap_or(false)
}

/// Closed to the tray. Say where Hunt went, the first time only
pub fn closed() {
    let told = crate::state::ctx().data.join("told-tray");
    if told.exists() || !notifies() { return; }
    let _ = std::fs::write(told, "");
    crate::state::notify("Hunt is still running", "Its icon is in the tray. Right-click it to quit.");
}

// ── notifications ────────────────────────────────────────────────────
/// Kept open: GNOME takes a program's notifications away when it leaves the bus
static BUS: Mutex<Option<Connection>> = Mutex::new(None);
static APP: AtomicBool = AtomicBool::new(false);

fn notifier<T>(call: impl FnOnce(&Proxy) -> zbus::Result<T>) -> zbus::Result<T> {
    let mut held = BUS.lock().unwrap_or_else(|e| e.into_inner());
    let c = match held.take() { Some(c) => c, None => bus()? };
    let name = "org.freedesktop.Notifications";
    let r = call(&Proxy::new(&c, name, "/org/freedesktop/Notifications", name)?);
    if r.is_ok() { *held = Some(c); } // else a new one next time
    r
}

/// The app can show notifications: it's the app, not `serve`, and the desktop has something that shows them
pub fn notifies() -> bool { APP.load(Ordering::SeqCst) && notifier(|p| p.call::<_, _, Vec<String>>("GetCapabilities", &())).is_ok() }

/// Names of programs and folders are in the text, and some desktops read it as markup
fn plain(body: &str, markup: bool) -> String { if markup { body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") } else { body.into() } }

pub fn start_notifying() {
    APP.store(true, Ordering::SeqCst);
    crate::state::set_notifier(|title, body| {
        let (title, body) = (title.to_string(), body.to_string());
        // scans call this: a desktop slow to answer holds up nothing
        std::thread::spawn(move || {
            let icon = crate::state::ctx().res.join("assets/icon.png").to_string_lossy().into_owned();
            let sent = notifier(|p| {
                let markup = p.call::<_, _, Vec<String>>("GetCapabilities", &())?.iter().any(|c| c == "body-markup");
                p.call::<_, _, u32>("Notify", &("Hunt", 0u32, icon.as_str(), title.as_str(), plain(&body, markup).as_str(), Vec::<&str>::new(), HashMap::<&str, Value>::new(), -1i32))
            });
            if let Err(e) = sent { eprintln!("Hunt couldn't show a notification: {e}"); }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn programs_get_the_systems_libraries_not_an_appimages() {
        let vars = [("LD_LIBRARY_PATH", "/tmp/.mount_H/usr/lib/:/tmp/.mount_H/lib/:"), ("XDG_DATA_DIRS", "/tmp/.mount_H/usr/share:/usr/share"), ("GDK_BACKEND", "x11"), ("APPIMAGE", "/home/me/Hunt.AppImage"), ("HOME", "/home/me")];
        let mine = |d| undo(vars.iter().map(|(k, v)| (k.to_string(), v.to_string())), d);
        let to = |k: &str, v: Option<&str>| (k.to_string(), v.map(String::from));
        assert_eq!(mine(Some("/tmp/.mount_H")), [to("LD_LIBRARY_PATH", None), to("XDG_DATA_DIRS", Some("/usr/share")), to("GDK_BACKEND", None), to("APPIMAGE", None)]);
        assert!(mine(None).is_empty());
        // whole names, not the start of one
        let near = [("HOME", "/srv/app2"), ("KUBECONFIG", "/srv/app2/kube:/srv/app-old/kube"), ("PATH", "/srv/app/usr/bin:/srv/app2/bin")];
        assert_eq!(undo(near.iter().map(|(k, v)| (k.to_string(), v.to_string())), Some("/srv/app")), [to("PATH", Some("/srv/app2/bin"))]);
    }

    #[test]
    fn a_folder_someone_named_appdir_is_not_ours() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        for d in ["app/usr/bin", "bin"] { std::fs::create_dir_all(base.join(d)).unwrap(); }
        std::os::unix::fs::symlink(base.join("app"), base.join("link")).unwrap();
        let ours = |dir: &str, exe: &str| unpacked(Some(base.join(dir).to_string_lossy().into_owned()), &base.join(exe)).is_some();
        assert!(ours("app", "app/usr/bin/Hunt") && ours("link", "app/usr/bin/Hunt"));
        // their home with Hunt somewhere in it, a folder next to it, one that's gone, and /usr with the .deb in it
        assert!(!ours("", "app/usr/bin/Hunt") && !ours("", "bin/Hunt") && !ours("ap", "app/usr/bin/Hunt") && !ours("gone", "app/usr/bin/Hunt"));
        assert!(unpacked(Some("/usr".into()), Path::new("/usr/bin/Hunt")).is_none() && unpacked(None, Path::new("/usr/bin/Hunt")).is_none());
    }

    #[test]
    fn a_running_hunt_keeps_its_own_files() {
        let t = tempfile::tempdir().unwrap();
        let res = t.path().join("real");
        std::fs::create_dir_all(res.join("public/js")).unwrap();
        std::fs::write(res.join("public/js/a.js"), "one").unwrap();
        std::fs::write(res.join("build.json"), "{}").unwrap();
        std::os::unix::fs::symlink(&res, t.path().join("link")).unwrap();
        let k = Kept::of(&t.path().join("link"));
        std::fs::write(res.join("public/js/a.js"), "two").unwrap();
        for at in ["link", "real"] { assert_eq!(k.get(&t.path().join(at).join("public/js/a.js")).unwrap(), b"one", "{at}"); }
        for other in ["link/public/js/b.js", "link/build.json", "public/js/a.js", "link/public/../public/js/a.js"] { assert!(k.get(&t.path().join(other)).is_none(), "{other}"); }
    }

    #[tokio::test]
    async fn without_certificates_the_web_is_refused_and_hunt_runs() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let c = reqwest::Client::builder().tls_certs_only([]).build().unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let key = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let tls = rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(vec![key.cert.der().clone()], rustls::pki_types::PrivateKeyDer::try_from(key.key_pair.serialize_der()).unwrap()).unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let l = l.into_std().unwrap(); l.set_nonblocking(false).unwrap();
            let (mut s, _) = l.accept().unwrap(); s.set_nonblocking(false).unwrap();
            let mut t = rustls::ServerConnection::new(std::sync::Arc::new(tls)).unwrap();
            let _ = rustls::Stream::new(&mut t, &mut s).read(&mut [0; 64]);
        });
        let e = c.get(format!("https://localhost:{port}/")).send().await.unwrap_err();
        assert!(format!("{e:?}").contains("UnknownIssuer"), "{e:?}");
    }

    #[test]
    fn text_from_programs_is_not_markup_and_an_item_names_its_owner() {
        assert_eq!((plain("<a href=x>&", true), plain("<b>", false)), ("&lt;a href=x&gt;&amp;".into(), "<b>".into()));
        assert_eq!([":1.42/org/ayatana/NotificationItem/x", ":1.42@/StatusNotifierItem", "org.kde.StatusNotifierItem-7-1"].map(owner), [":1.42", ":1.42", "org.kde.StatusNotifierItem-7-1"]);
    }
}
