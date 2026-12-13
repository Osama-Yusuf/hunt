//! macOS bits the shell needs: Touch ID, Launch at Login, and knowing when the Mac locks.
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSDistributedNotificationCenter, NSError, NSNotification, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use std::ptr::NonNull;

/// Touch ID, or the login password when there's no sensor or the lid is closed. The prompt reads
/// "Hunt is trying to <reason>". Blocks until answered; true only when it's you.
pub fn authenticate(reason: &str) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let ctx = unsafe { LAContext::new() };
    let reply = RcBlock::new(move |ok: Bool, _err: *mut NSError| { let _ = tx.send(ok.as_bool()); });
    unsafe { ctx.evaluatePolicy_localizedReason_reply(LAPolicy::DeviceOwnerAuthentication, &NSString::from_str(reason), &reply) };
    rx.recv().unwrap_or(false)
}

pub fn launch_at_login() -> bool {
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

pub fn set_launch_at_login(on: bool) -> Result<(), String> {
    let s = unsafe { SMAppService::mainAppService() };
    let r = unsafe { if on { s.registerAndReturnError() } else { s.unregisterAndReturnError() } };
    r.map_err(|e| e.localizedDescription().to_string())
}

/// Calls `f` when the screen locks or the Mac goes to sleep. Lives as long as the app.
pub fn on_lock(f: impl Fn() + 'static) {
    let f = std::rc::Rc::new(f);
    let block = { let f = f.clone(); RcBlock::new(move |_: NonNull<NSNotification>| f()) };
    unsafe {
        let center = NSDistributedNotificationCenter::defaultCenter();
        let _ = center.addObserverForName_object_queue_usingBlock(Some(&NSString::from_str("com.apple.screenIsLocked")), None, None, &block);
        let ws = objc2_app_kit::NSWorkspace::sharedWorkspace().notificationCenter();
        let sleep = RcBlock::new(move |_: NonNull<NSNotification>| f());
        let _ = ws.addObserverForName_object_queue_usingBlock(Some(objc2_app_kit::NSWorkspaceWillSleepNotification), None, None, &sleep);
    }
}

/// A banner from Hunt in Notification Center. macOS asks once whether Hunt may notify;
/// outside an app bundle (cargo run, `serve`) there's no Notification Center, so nothing shows.
pub fn notify(title: &str, body: &str) {
    use objc2_foundation::{NSBundle, NSUUID};
    use objc2_user_notifications::{UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest, UNUserNotificationCenter};
    static ASKED: std::sync::Once = std::sync::Once::new();
    if NSBundle::mainBundle().bundleIdentifier().is_none() { return; }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    ASKED.call_once(|| {
        let done = RcBlock::new(|_: Bool, _: *mut NSError| {});
        center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &done);
    });
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    let req = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSUUID::new().UUIDString(), &content, None);
    center.addNotificationRequest_withCompletionHandler(&req, None);
}

const OFF: [&str; 2] = ["WebKitDebugAcceleratedDrawingEnabled", "NSAutoFillHeuristicsEnabled"];

/// Defaults for this run only: registered, not saved, so nothing lands in your preferences, and a
/// key a later macOS drops does nothing.
/// - WebKit draws the page on the GPU by default, and then its GPU process holds ~90 MB more each
///   time the page repaints (Apps does every few seconds), so the total swings by that much. Drawn
///   on the CPU it looks the same and stays flat, for ~0.2% of a core.
/// - Once the window has focus, AppKit looks for password and contact fields to AutoFill and starts
///   an 11 MB helper for it. Hunt has none.
pub fn register_defaults() {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSDictionary, NSNumber, NSUserDefaults};
    let no = NSNumber::new_bool(false);
    let v: &AnyObject = &no;
    let keys = OFF.map(NSString::from_str);
    let d = NSDictionary::from_slices(&keys.each_ref().map(|k| &**k), &[v; OFF.len()]);
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&d) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn gpu_drawing_and_autofill_are_off() {
        use objc2_foundation::{NSString, NSUserDefaults};
        let d = NSUserDefaults::standardUserDefaults();
        super::register_defaults();
        for k in super::OFF {
            let key = NSString::from_str(k);
            assert!(d.objectForKey(&key).is_some(), "{k}");
            assert!(!d.boolForKey(&key), "{k}");
        }
    }
}
