//! The app around the page: one window, the menu bar icon, the menus, and the lock.
//! The window is destroyed when closed, so a hidden Hunt holds no web view at all; the
//! server and the menu bar keep running and a new window opens in a blink.
//!
//! Hunt holds the keys to your machines, so it opens with Touch ID (or the login password)
//! and locks again when the Mac does. Fails closed: the window shows the lock page and the
//! dashboard only loads after Touch ID says yes. Touch ID is also what hands the window the API's
//! key (auth.rs), and locking takes it back, so nothing else on this Mac can use the API either.
//! Remote actions still need their own Touch ID.
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};

static LOCKED: AtomicBool = AtomicBool::new(true);
static PRIVATE_WEBKIT: AtomicBool = AtomicBool::new(false);
static ASKING: AtomicBool = AtomicBool::new(false);
static QUITTING: AtomicBool = AtomicBool::new(false);

/// 127.0.0.1, never localhost: macOS tries ::1 first, where any local process could listen and
/// take the key from the unlock navigation
fn url(path: &str) -> tauri::Url { format!("http://127.0.0.1:{}{path}", crate::server::port()).parse().unwrap() }

/// Show the window, making it if it's gone
fn show(app: &AppHandle) {
    let _ = app.set_dock_visibility(true);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        unlock(app);
        return;
    }
    let start = match crate::auth::current() {
        Some(k) if !LOCKED.load(Ordering::SeqCst) => format!("/__auth/{k}"),
        _ => "/lock?asking=1".into(),
    };
    let handle = app.clone();
    let built = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url(&start)))
        .incognito(demo_mode() || PRIVATE_WEBKIT.load(Ordering::SeqCst))
        .title("Hunt")
        .inner_size(1400.0, 850.0)
        .min_inner_size(800.0, 500.0)
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        // y is the height of the area the buttons sit in, not their top (as Electron had it):
        // 21 centres the 16pt buttons in the page's 38px title bar
        .traffic_light_position(tauri::LogicalPosition::new(16.0, 21.0))
        .background_color(tauri::window::Color(12, 13, 15, 255))
        .initialization_script("window.__HUNT_APP__ = true;")
        // nothing but the lock page while locked; the lock page's button asks again
        .on_navigation(move |u| {
            // links away from Hunt open in the browser, not in this window
            let ours = matches!(u.host_str(), Some("localhost" | "127.0.0.1")) && u.port() == Some(crate::server::port());
            if !ours { open_in_browser(u); return false; }
            if u.path() == "/__unlock" {
                // unlocked but the page lost its cookie (the server sent it to /lock): hand it the key again
                if LOCKED.load(Ordering::SeqCst) { unlock(&handle) } else { let h = handle.clone(); std::thread::spawn(move || enter(&h)); }
                return false;
            }
            !LOCKED.load(Ordering::SeqCst) || u.path() == "/lock" || u.path().starts_with("/lock/")
        })
        // links that open a new window go to the browser
        .on_new_window(|u, _| { open_in_browser(&u); tauri::webview::NewWindowResponse::Deny })
        .build();
    if let Ok(w) = built {
        let _ = w.set_focus();
        unlock(app);
    }
}

/// http(s) only: a page can't make Hunt open file: or app URL schemes
fn open_in_browser(u: &tauri::Url) {
    if matches!(u.scheme(), "http" | "https") { let _ = std::process::Command::new("/usr/bin/open").arg(u.as_str()).spawn(); }
}

fn unlock(app: &AppHandle) {
    if !LOCKED.load(Ordering::SeqCst) || ASKING.swap(true, Ordering::SeqCst) { return; }
    let app = app.clone();
    std::thread::spawn(move || {
        // a demo with its own data folder holds nothing real, so recording takes need no Touch ID
        let isolated = crate::state::ctx().demo && crate::migration::var_os("HUNT_DATA").is_some();
        let ok = isolated || crate::mac::authenticate("unlock");
        ASKING.store(false, Ordering::SeqCst);
        let Some(w) = app.get_webview_window("main") else { return };
        if ok {
            crate::auth::issue();
            LOCKED.store(false, Ordering::SeqCst);
            enter(&app);
        } else {
            let _ = w.eval("document.querySelectorAll('button').forEach(b => b.disabled = false)");
        }
    });
}

/// The window shows the key once and gets it back as a cookie
fn enter(app: &AppHandle) {
    if let (Some(w), Some(k)) = (app.get_webview_window("main"), crate::auth::current()) { let _ = w.navigate(url(&format!("/__auth/{k}"))); }
}

fn lock(app: &AppHandle) {
    if LOCKED.swap(true, Ordering::SeqCst) { return; }
    crate::auth::revoke();
    // the dashboard is gone from the window, not just hidden
    if let Some(w) = app.get_webview_window("main") { let _ = w.navigate(url("/lock")); }
}

/// A menu command for the page (window.huntCommand), opening the window first if needed
fn command(app: &AppHandle, cmd: &str) {
    let fresh = app.get_webview_window("main").is_none();
    show(app);
    if fresh || LOCKED.load(Ordering::SeqCst) { return; }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.eval(format!("window.huntCommand?.({})", serde_json::json!(cmd)));
    }
}

fn quit(app: &AppHandle) { QUITTING.store(true, Ordering::SeqCst); app.exit(0); }

/// Nav order, as in public/js/tabprefs.js
const TABS: [(&str, &str); 9] = [("home", "Home"), ("servers", "Ports"), ("sessions", "Sessions"), ("containers", "Containers"),
    ("apps", "Apps"), ("coding", "Agents"), ("machines", "Machines"), ("storage", "Storage"), ("jobs", "Jobs")];

/// Rebuild the menu bar after the shown tabs change
pub fn refresh_menu() {
    let Some(app) = crate::update::APP.get().cloned() else { return };
    let h = app.clone();
    let _ = app.run_on_main_thread(move || { if let Ok(m) = app_menu(&h) { let _ = h.set_menu(m); } });
}

fn app_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let item = |id: &str, label: &str, accel: Option<&str>| MenuItem::with_id(app, id, label, true, accel);
    let sep = || PredefinedMenuItem::separator(app);
    let about = PredefinedMenuItem::about(app, Some("About Hunt"), None)?;
    // ⌘1–9 follow the tabs shown, in nav order
    let hidden = crate::state::ctx().settings.get()["hiddenTabs"].clone();
    let shown: Vec<_> = TABS.iter().filter(|(id, _)| *id == "home" || !hidden.as_array().is_some_and(|a| a.iter().any(|t| t == id))).collect();
    let view = Submenu::with_items(app, "View", true, &[&item("find", "Find", Some("Cmd+F"))?, &item("ask", "Ask Hunt", Some("Cmd+K"))?, &sep()?])?;
    for (i, (id, label)) in shown.iter().enumerate() { view.append(&item(&format!("tab-{id}"), label, Some(&format!("Cmd+{}", i + 1)))?)?; }
    view.append_items(&[&sep()?,
        &item("group-menu", "Next Grouping", Some("Shift+Cmd+G"))?, &sep()?,
        &item("theme", "Toggle Appearance", Some("Shift+Cmd+L"))?, &sep()?,
        &item("reload", "Reload", Some("Cmd+R"))?, &sep()?,
        &PredefinedMenuItem::fullscreen(app, None)?])?;
    Menu::with_items(app, &[
        &Submenu::with_items(app, "Hunt", true, &[
            &about, &item("update", "Check for Updates…", None)?, &sep()?, &item("settings", "Settings…", Some("Cmd+,"))?, &sep()?,
            &PredefinedMenuItem::services(app, None)?, &sep()?,
            &PredefinedMenuItem::hide(app, None)?, &PredefinedMenuItem::hide_others(app, None)?, &PredefinedMenuItem::show_all(app, None)?, &sep()?,
            &item("quit", "Quit Hunt", Some("Cmd+Q"))?,
        ])?,
        &Submenu::with_items(app, "File", true, &[&item("export", "Export…", Some("Shift+Cmd+E"))?, &sep()?, &PredefinedMenuItem::close_window(app, None)?])?,
        &Submenu::with_items(app, "Edit", true, &[
            &PredefinedMenuItem::undo(app, None)?, &PredefinedMenuItem::redo(app, None)?, &sep()?,
            &PredefinedMenuItem::cut(app, None)?, &PredefinedMenuItem::copy(app, None)?, &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ])?,
        &view,
        &Submenu::with_items(app, "Go", true, &[&item("back", "Dashboard", Some("Cmd+["))?, &item("history", "History", Some("Cmd+Y"))?])?,
        &Submenu::with_items(app, "Window", true, &[&PredefinedMenuItem::minimize(app, None)?, &PredefinedMenuItem::maximize(app, None)?])?,
        &Submenu::with_items(app, "Help", true, &[&item("help", "Keyboard Shortcuts   ?", None)?])?,
    ])
}

fn listeners(n: usize) -> String { format!("Hunt: {n} listener{}", if n == 1 { "" } else { "s" }) }

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let count = MenuItem::with_id(app, "count", listeners(0), false, None::<&str>)?;
    let login = CheckMenuItem::with_id(app, "login", "Launch at Startup", true, crate::mac::launch_at_login(), None::<&str>)?;
    let menu = Menu::with_items(app, &[
        &count, &PredefinedMenuItem::separator(app)?,
        &MenuItem::with_id(app, "show", "Show Dashboard", true, None::<&str>)?,
        &MenuItem::with_id(app, "open-history", "Open History", true, None::<&str>)?,
        &PredefinedMenuItem::separator(app)?, &login, &PredefinedMenuItem::separator(app)?,
        &MenuItem::with_id(app, "quit", "Quit Hunt", true, None::<&str>)?,
    ])?;
    let res = crate::state::ctx().res.join("assets/trayTemplate@2x.png");
    let icon = tauri::image::Image::from_path(&res).unwrap_or_else(|_| app.default_window_icon().unwrap().clone());
    let t = TrayIconBuilder::with_id("tray").icon(icon).icon_as_template(true).menu(&menu).show_menu_on_left_click(true).tooltip("Hunt").build(app)?;
    // the count, refreshed from the scan Hunt already runs
    let login2 = login.clone();
    tauri::async_runtime::spawn(async move {
        let mut last = usize::MAX;
        loop {
            let n = crate::state::ctx().ports().len();
            if n != last { last = n; let _ = count.set_text(listeners(n)); let _ = t.set_tooltip(Some(listeners(n))); }
            let _ = login2.set_checked(crate::mac::launch_at_login());
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    });
    Ok(())
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "quit" => quit(app),
        "show" => show(app),
        "open-history" => { show(app); if !LOCKED.load(Ordering::SeqCst) { if let Some(w) = app.get_webview_window("main") { let _ = w.navigate(url("/history")); } } }
        "login" => { let _ = crate::mac::set_launch_at_login(!crate::mac::launch_at_login()); }
        "reload" => if let Some(w) = app.get_webview_window("main") { let _ = w.eval("location.reload()"); },
        "count" => {}
        cmd => command(app, cmd),
    }
}

/// Where public/, views/ and the helpers live: the bundle's Resources, or the repo in development
fn resources(app: &AppHandle) -> std::path::PathBuf {
    if let Some(p) = crate::migration::var_os("HUNT_RES") { return p.into(); }
    match app.path().resource_dir() {
        Ok(r) if r.join("public/index.html").exists() => r,
        _ => std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf(),
    }
}

fn demo_mode() -> bool { crate::migration::var("HUNT_DEMO").as_deref() == Ok("1") }

/// Data dir, settings file and demo flag, with the same env overrides the Node app had
fn start(res: std::path::PathBuf, desktop: bool) -> &'static crate::state::Ctx {
    let demo = demo_mode();
    let home = crate::util::home();
    let data = crate::migration::var_os("HUNT_DATA").map(Into::into);
    let settings = crate::migration::var_os("HUNT_SETTINGS").map(Into::into);
    let (data, settings, ready) = if demo {
        let (data, settings) = crate::migration::demo_paths(&home, data, settings)
            .unwrap_or_else(|e| { eprintln!("Invalid demo directory: {e}"); std::process::exit(1) });
        (data, settings, true)
    } else {
        // the web view's store is optional; it never holds back the user's data
        crate::migration::startup_paths(&home, data, settings, crate::migration::wait_for_previous_quit)
    };
    if ready && desktop && crate::migration::var_os("HUNT_STORAGE_ROOT").is_none() && !demo {
        if let Err(e) = crate::migration::login_item(&res, &data) { crate::migration::warn(format!("Login item migration: {e}")); }
        match crate::migration::wait_for_previous_quit() {
            Ok(()) => crate::sources::jobs::Jobs::default().migrate(&data),
            Err(e) => crate::migration::warn(format!("Job migration will retry on the next launch: {e}")),
        }
    }
    let c = crate::state::init(res, data, settings, demo);
    tauri::async_runtime::spawn(c.ports_loop());
    tauri::async_runtime::spawn(c.housekeeping());
    for id in crate::sources::IDS { tauri::async_runtime::spawn(c.sources.run(c, id)); }
    c
}

/// `Hunt serve`: the backend alone, no window (tests, and a browser on localhost). No Touch ID
/// here: whoever started it gets the key on stdout.
pub fn serve() {
    let res = crate::migration::var_os("HUNT_RES").map(Into::into).unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf());
    let l = crate::server::bind().unwrap_or_else(|e| { eprintln!("Hunt: port {} is taken ({e})", crate::server::port()); std::process::exit(1) });
    println!("Hunt: open http://127.0.0.1:{}/__auth/{}", crate::server::port(), crate::auth::issue());
    tauri::async_runtime::block_on(async move { start(res, false); crate::server::serve(l).await });
}

fn focus_previous() -> bool {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(
        &objc2_foundation::NSString::from_str(crate::migration::OLD_ID));
    apps.iter().find(|app| crate::migration::previous_uses_store(app.processIdentifier())).is_some_and(|app| crate::migration::wake_previous() ||
        app.activateWithOptions(NSApplicationActivationOptions::empty()))
}

/// Another program has Hunt's port (an old Hunt still in the menu bar, say): say so and stop
fn taken(e: std::io::Error) -> ! {
    if e.kind() == std::io::ErrorKind::AddrInUse && focus_previous() { std::process::exit(0); }
    let msg = format!("Port {} is in use ({e}). Quit the copy already running on this port and reopen Hunt.", crate::server::port());
    let _ = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv", "-e", "display alert \"Hunt can't start\" message (item 1 of argv) as critical", "-e", "end run", &msg]).status();
    std::process::exit(1)
}

pub fn run() {
    // Info.plist sets it for our allocator, which read it before main. What we start (your shells,
    // agents, dev servers) keeps macOS's default. One thread still, so this is safe
    unsafe { std::env::remove_var("MallocSpaceEfficient") };
    let arg = |n| std::env::args().nth(n).unwrap_or_default();
    match arg(1).as_str() {
        // keeps a dev server going without the window (sources/servers.rs starts these). It forks, so before anything of macOS's
        "run-server" => crate::runner::server::main(&arg(2), &arg(3)),
        "print-env" => return crate::runner::server::print_env(&arg(2)),
        _ => {}
    }
    crate::mac::register_defaults();
    match std::env::args().nth(1).as_deref() {
        Some("serve") => return serve(),
        // an agent run, inside its tmux session (sources/agents.rs starts these)
        Some("run-agent") => return crate::runner::main(&std::env::args().nth(2).unwrap_or_default()),
        _ => {}
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let listener = crate::server::bind().unwrap_or_else(|e| taken(e));
            let h = app.handle().clone();
            let home = crate::util::home();
            let previous = if demo_mode() { None } else {
                let custom = crate::migration::var_os("HUNT_DATA");
                crate::migration::desktop_stores(&home, custom.as_deref().map(std::path::Path::new),
                    crate::migration::wait_for_previous_quit, crate::migration::reserve_previous_socket)
                    .unwrap_or_else(|e| {
                        PRIVATE_WEBKIT.store(true, Ordering::SeqCst);
                        crate::migration::warn(format!("Desktop store handoff: {e}. Using a private web view for this launch."));
                        None
                    })
            };
            start(resources(&h), true);
            if let Some(socket) = previous {
                let handle = h.clone();
                crate::migration::listen_for_previous(socket, move || show(&handle));
            }
            crate::update::start(h.clone());
            crate::state::set_notifier(crate::mac::notify);
            tauri::async_runtime::spawn(crate::server::serve(listener));
            app.set_menu(app_menu(&h)?)?;
            app.on_menu_event(|app, e| on_menu(app, e.id().as_ref()));
            tray(&h)?;
            let lh = h.clone();
            crate::mac::on_lock(move || lock(&lh));
            show(&h);
            Ok(())
        })
        .on_window_event(|w, e| {
            // closing the window frees its web view; Hunt keeps running in the menu bar
            if let WindowEvent::Destroyed = e { let _ = w.app_handle().set_dock_visibility(false); }
        })
        .build(tauri::generate_context!())
        .expect("Hunt failed to start")
        .run(|app, e| match e {
            RunEvent::Exit => crate::migration::release_socket(),
            RunEvent::ExitRequested { api, code: None, .. } if !QUITTING.load(Ordering::SeqCst) => api.prevent_exit(),
            RunEvent::Reopen { .. } => show(app),
            _ => {}
        });
}
