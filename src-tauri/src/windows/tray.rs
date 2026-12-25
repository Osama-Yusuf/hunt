//! Hunt's icon by the clock, and its notifications. With the icon there, closing the window frees
//! the page and leaves the server running; quitting is in the icon's menu.
use crate::state::ctx;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::AppHandle;
use windows::core::{Result, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager, ToastTemplateType};
use windows_sys::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};

/// What Windows files the notifications under: the identifier in tauri.conf.json
const ID: &str = "com.hunt.desktop";
type Show = fn(&AppHandle);
static APP: OnceLock<(AppHandle, Show)> = OnceLock::new();
static QUITTING: AtomicBool = AtomicBool::new(false);

fn listeners(n: usize) -> String { format!("Hunt: {n} listener{}", if n == 1 { "" } else { "s" }) }

/// Put the icon up. When Windows won't have it, closing the window quits, or nothing could bring Hunt back
pub fn start(app: &AppHandle, show: Show) -> tauri::Result<()> {
    let count = MenuItem::with_id(app, "count", listeners(0), false, None::<&str>)?;
    let menu = Menu::with_items(app, &[
        &count, &PredefinedMenuItem::separator(app)?,
        &MenuItem::with_id(app, "show", "Open Hunt", true, None::<&str>)?,
        &MenuItem::with_id(app, "quit", "Quit Hunt", true, None::<&str>)?,
    ])?;
    let mut t = TrayIconBuilder::with_id("tray").menu(&menu).show_menu_on_left_click(false).tooltip("Hunt")
        .on_menu_event(move |app, e| match e.id().as_ref() { "show" => show(app), "quit" => quit(app), _ => {} })
        .on_tray_icon_event(move |t, e| if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e { show(t.app_handle()) });
    if let Some(i) = app.default_window_icon() { t = t.icon(i.clone()); }
    let t = t.build(app)?;
    // the count, from the scan Hunt already runs
    tauri::async_runtime::spawn(async move {
        let mut last = usize::MAX;
        loop {
            let n = ctx().ports().len();
            if n != last { last = n; let _ = count.set_text(listeners(n)); let _ = t.set_tooltip(Some(listeners(n))); }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    });
    register();
    let _ = APP.set((app.clone(), show));
    crate::state::set_notifier(notify);
    Ok(())
}

fn quit(app: &AppHandle) { QUITTING.store(true, Ordering::SeqCst); app.exit(0); }

/// The last window closed: true to go on without one
pub fn stays() -> bool { APP.get().is_some() && !QUITTING.load(Ordering::SeqCst) }

/// The window is gone. Say where Hunt went, the first time only
pub fn closed() {
    let told = ctx().data.join("told-tray");
    if !stays() || told.exists() { return; }
    let _ = std::fs::write(told, "");
    notify("Hunt is still running", "Its icon is by the clock. Right-click it to quit.");
}

/// The name and picture on notifications, which Windows looks up by ID
fn register() {
    use crate::sys::wide;
    let set = |name: &str, value: &str| {
        let v = wide(value);
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, wide(&format!(r"Software\Classes\AppUserModelId\{ID}")).as_ptr(), wide(name).as_ptr(), REG_SZ, v.as_ptr().cast(), v.len() as u32 * 2) };
    };
    set("DisplayName", "Hunt");
    set("IconUri", &ctx().res.join("assets").join("icon.png").to_string_lossy());
}

fn notify(title: &str, body: &str) { if let Err(e) = toast(title, body) { eprintln!("Windows didn't show a notification: {e}"); } }

/// The words go in as text, never as markup: a port's name comes from a project's folder
fn message(title: &str, body: &str) -> Result<XmlDocument> {
    let xml = ToastNotificationManager::GetTemplateContent(ToastTemplateType::ToastText02)?;
    let lines = xml.GetElementsByTagName(&"text".into())?;
    for (i, s) in [title, body].into_iter().enumerate() {
        let s: String = s.chars().filter(|c| !c.is_control() || *c == '\n').collect(); // XML has no place for them
        lines.Item(i as u32)?.AppendChild(&xml.CreateTextNode(&HSTRING::from(s))?)?;
    }
    Ok(xml)
}

fn toast(title: &str, body: &str) -> Result<()> {
    let t = ToastNotification::CreateToastNotification(&message(title, body)?)?;
    t.Activated(&TypedEventHandler::new(|_, _| {
        if let Some((app, show)) = APP.get() { let h = app.clone(); let _ = app.run_on_main_thread(move || show(&h)); }
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&ID.into())?.Show(&t)
}

#[cfg(test)]
#[test]
fn a_notification_says_what_it_was_given() {
    let xml = message("Port 3000 & <b>up</b>", "a\u{1b}\"b\"\nc").unwrap().GetXml().unwrap().to_string().replace("\r\n", "\n");
    assert!(xml.contains("<text id=\"1\">Port 3000 &amp; &lt;b&gt;up&lt;/b&gt;</text>") && xml.contains("a\"b\"\nc</text>"), "{xml}");
    assert!(include_str!("../../tauri.conf.json").contains(&format!("\"identifier\": \"{ID}\"")));
}
