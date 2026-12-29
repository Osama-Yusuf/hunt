//! The app around the page on Linux and Windows: one window with the system's own title bar.
//! Closing it leaves Hunt in the tray: always on Windows, on Linux when the desktop shows its icon there
//! (linux/desktop.rs), or it quits. There's no Touch ID to ask, so the window opens unlocked; the API's key still goes to this window alone (auth.rs).
use std::path::PathBuf;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

fn demo_mode() -> bool { crate::migration::var("HUNT_DEMO").as_deref() == Ok("1") }

/// 127.0.0.1, never localhost, which may resolve to ::1, where any local process could listen
fn url(path: &str) -> tauri::Url { format!("http://127.0.0.1:{}{path}", crate::server::port()).parse().unwrap() }

/// The app menu lists the tabs on a Mac; there's none here
pub fn refresh_menu() {}

fn show(app: &AppHandle) { window(app, true) }

fn window(app: &AppHandle, focus: bool) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let handle = app.clone();
    let built = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url(&format!("/__auth/{}", crate::auth::issue()))))
        .incognito(demo_mode())
        .title("Hunt")
        .inner_size(1400.0, 850.0)
        .min_inner_size(800.0, 500.0)
        .prevent_overflow() // a laptop's screen may be smaller than that
        .center()
        .focused(focus)
        .background_color(tauri::window::Color(12, 13, 15, 255))
        // the browser's own menu (Back, Save as, Print) stays only where there is text to copy or paste
        .initialization_script("window.__HUNT_APP__ = true; addEventListener('contextmenu', e => { \
            if (!e.target.closest?.('input, textarea, .xterm') && !String(getSelection())) e.preventDefault(); });")
        .on_navigation(move |u| {
            // links away from Hunt open in the browser, not in this window
            let ours = matches!(u.host_str(), Some("localhost" | "127.0.0.1")) && u.port() == Some(crate::server::port());
            if !ours { open_in_browser(u); return false; }
            // the page lost its cookie and the server sent it to /lock: its button gets the key again
            if u.path() == "/__unlock" {
                if let (Some(w), Some(k)) = (handle.get_webview_window("main"), crate::auth::current()) {
                    std::thread::spawn(move || { let _ = w.navigate(url(&format!("/__auth/{k}"))); });
                }
                return false;
            }
            true
        })
        .on_new_window(|u, _| { open_in_browser(&u); tauri::webview::NewWindowResponse::Deny })
        .build();
    if let Err(e) = built { stop(&format!("Hunt couldn't open its window: {e}")); }
}

/// http(s) only: a page can't make Hunt open files or other programs' addresses. The address is
/// one argument to a program, never text for a shell.
fn open_in_browser(u: &tauri::Url) {
    if !matches!(u.scheme(), "http" | "https") { return; }
    #[cfg(windows)]
    let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", u.as_str()]).spawn();
    #[cfg(not(windows))]
    let _ = crate::sources::apps::open(u.as_str());
}

/// Say why Hunt can't run, and end. Started from a menu, nobody sees stderr.
fn stop(msg: &str) -> ! {
    eprintln!("{msg}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        unsafe { MessageBoxW(std::ptr::null_mut(), wide(msg).as_ptr(), wide("Hunt").as_ptr(), MB_ICONERROR) };
    }
    std::process::exit(1)
}

/// Where public/ and views/ live: beside the program once it's installed, or the repo in development
fn resources(app: Option<&AppHandle>) -> PathBuf {
    if let Some(p) = crate::migration::var_os("HUNT_RES") { return p.into(); }
    app.and_then(|a| a.path().resource_dir().ok()).filter(|r| r.join("public/index.html").exists())
        .unwrap_or_else(|| crate::util::repo())
}

fn start(res: PathBuf) {
    let home = crate::util::home();
    let (data, settings) = if demo_mode() { crate::migration::demo_paths(&home).unwrap_or_else(|e| stop(&format!("Invalid demo directory: {e}"))) }
        else { crate::migration::paths(&home) };
    if let Err(e) = std::fs::create_dir_all(&data) { stop(&format!("Hunt can't use {}: {e}", data.display())); }
    // in development a changed page shows on reload
    #[cfg(target_os = "linux")]
    if res != crate::util::repo() { crate::desktop::keep(&res); }
    let c = crate::state::init(res, data, settings, demo_mode());
    tauri::async_runtime::spawn(c.ports_loop());
    tauri::async_runtime::spawn(c.housekeeping());
    // only the sources this system has
    for id in ["home", "sessions", "containers", "k8s", "coding", "limits", "machines", "jobs", "apps", "storage"] { tauri::async_runtime::spawn(c.sources.run(c, id)); }
}

fn bind() -> std::net::TcpListener {
    let port = crate::server::port();
    crate::server::bind().unwrap_or_else(|e| stop(&format!("Port {port} is in use ({e}). Quit the copy already running on this port and reopen Hunt.")))
}

/// `Hunt serve`: the backend alone, no window. Whoever started it gets the key on stdout.
fn serve() {
    let l = bind();
    println!("Hunt: open http://127.0.0.1:{}/__auth/{}", crate::server::port(), crate::auth::issue());
    tauri::async_runtime::block_on(async move { start(resources(None)); crate::server::serve(l).await });
}

pub fn run() {
    if std::env::args().nth(1).as_deref() == Some("serve") { return serve(); }
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .setup(|app| {
            // Windows 11 comes with it and the installer fetches it, but a copied or cleaned-up PC can lack it
            if cfg!(windows) && tauri::webview_version().is_err() { stop("Hunt shows its window with Microsoft Edge WebView2, which this PC doesn't have. Get it from https://go.microsoft.com/fwlink/p/?LinkId=2124703, then open Hunt again."); }
            let listener = bind();
            start(resources(Some(app.handle())));
            tauri::async_runtime::spawn(crate::server::serve(listener));
            crate::update::start();
            #[cfg(windows)]
            if let Err(e) = crate::tray::start(app.handle(), show) { eprintln!("No icon by the clock: {e}"); }
            #[cfg(target_os = "linux")]
            {
                crate::desktop::start_notifying();
                if let Err(e) = crate::desktop::tray(app.handle(), show, |app| window(app, false)) { eprintln!("No tray icon: {e}"); }
            }
            show(app.handle());
            // only this window has the key, so the first socket is its page's (scripts/cross-platform/window.sh waits for this)
            tauri::async_runtime::spawn(async {
                while crate::state::ctx().hub.clients() == 0 { tokio::time::sleep(std::time::Duration::from_millis(250)).await; }
                println!("Hunt: the page is connected");
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| stop(&format!("Hunt couldn't start: {e}")))
        .run(|_app, _e| {
            #[cfg(windows)]
            match _e {
                tauri::RunEvent::WindowEvent { event: tauri::WindowEvent::Destroyed, .. } => crate::tray::closed(),
                tauri::RunEvent::ExitRequested { api, code: None, .. } if crate::tray::stays() => api.prevent_exit(),
                _ => {}
            }
            // the last window closed, which frees its web view. Quitting from the tray has a code
            #[cfg(target_os = "linux")]
            if let tauri::RunEvent::ExitRequested { api, code: None, .. } = _e { if crate::desktop::in_tray() { api.prevent_exit(); crate::desktop::closed(); } }
        });
}
