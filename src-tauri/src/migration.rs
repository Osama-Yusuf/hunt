//! Names that shipped in earlier desktop releases.
pub(crate) mod job_logs;
mod usage;

pub const UPGRADE_MARKER: &str = ".hunt-upgrade";
// macOS stamps these per writing process, so no copy can ever match them.
const KERNEL_ATTRS: [&str; 2] = ["com.apple.provenance", "com.apple.macl"];

use std::os::unix::net::UnixListener;
use std::{
    ffi::{CString, OsString},
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

// Older agents sign these v1 domains. Keep the bytes stable for both generations.
pub const PAIR_DOMAIN: &str = "devdock-pair-v1|";
pub const ACTION_DOMAIN: &str = "devdock-action-v1";

pub const OLD_JOB_PREFIX: &str = "dev.devdock.";
pub const OLD_CRON_OFF: &str = "#devdock-off# ";
pub const OLD_TMUX_TARGET: &str = "devdock";
pub const OLD_DELETE_SUFFIX: &str = ".devdock-deleting";
pub const OLD_STAGING_PREFIX: &str = ".devdock-deleting-";
pub const OLD_STAGING_ATTR: &str = "com.devdock.staging";
pub const OLD_ID: &str = "com.devdock.desktop";
pub const OLD_AGENT: &str = "devdock-agent";
pub const OLD_SESSION: &str = "devdock-agent-";
pub const OLD_RUNS: &str = "devdock-agents";

pub fn var_os(name: &str) -> Option<OsString> {
    std::env::var_os(name)
        .or_else(|| std::env::var_os(format!("DEVDOCK_{}", name.strip_prefix("HUNT_")?)))
}

pub fn var(name: &str) -> Result<String, std::env::VarError> {
    var_os(name)
        .ok_or(std::env::VarError::NotPresent)?
        .into_string()
        .map_err(std::env::VarError::NotUnicode)
}

// The legacy executable dispatches run-agent before initializing desktop state.
pub fn previous_uses_store(pid: i32) -> bool {
    uses_store(crate::procs::argv(pid).as_deref())
}

fn uses_store(argv: Option<&[String]>) -> bool {
    argv.and_then(|args| args.get(1)).is_none_or(|arg| arg != "run-agent")
}

pub fn wait_for_previous_quit() -> io::Result<()> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match require_previous_quit() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && std::time::Instant::now() < until =>
                std::thread::sleep(std::time::Duration::from_millis(100)),
            result => return result,
        }
    }
}

pub fn require_previous_quit() -> io::Result<()> {
    use objc2_app_kit::NSRunningApplication;
    let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(
        &objc2_foundation::NSString::from_str(OLD_ID));
    let busy = || io::Error::new(io::ErrorKind::WouldBlock, "Quit DevDock before opening Hunt");
    if apps.iter().any(|app| previous_uses_store(app.processIdentifier())) { return Err(busy()); }

    // Unbundled desktop and serve processes can open the same user's store.
    let matches = std::process::Command::new("/usr/bin/pgrep")
        .args(["-ix", "-u", &unsafe { libc::geteuid() }.to_string(), "devdock"]).output()?;
    if matches.status.code() == Some(1) { return Ok(()); }
    if !matches.status.success() { return Err(io::Error::other("Could not check for DevDock")); }
    for pid in String::from_utf8_lossy(&matches.stdout).split_whitespace() {
        let pid = pid.parse().map_err(|_| io::Error::other("Invalid PID from pgrep"))?;
        if previous_uses_store(pid) { return Err(busy()); }
    }
    Ok(())
}

// macOS stores the ordered ACL separately from listxattr. Request only that
// attribute, without following links. REPORT_FULLSIZE includes any truncated bytes.
fn extended_security(path: &Path) -> io::Result<Vec<u8>> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT, reserved: 0,
        commonattr: libc::ATTR_CMN_EXTENDED_SECURITY, volattr: 0, dirattr: 0, fileattr: 0, forkattr: 0,
    };
    let mut buf = vec![0u8; 256];
    loop {
        let rc = unsafe { libc::getattrlist(path.as_ptr(), (&raw mut attrs).cast(), buf.as_mut_ptr().cast(),
            buf.len(), libc::FSOPT_NOFOLLOW | libc::FSOPT_REPORT_FULLSIZE) };
        if rc != 0 { return Err(io::Error::last_os_error()); }
        let size = u32::from_ne_bytes(buf[..4].try_into().unwrap()) as usize;
        if size < 4 + size_of::<libc::attrreference_t>() { return Err(io::Error::other("Missing ACL attribute")); }
        if size <= buf.len() { buf.truncate(size); return Ok(buf); }
        buf.resize(size, 0);
    }
}

fn same_tree(a: &Path, b: &Path) -> io::Result<bool> {
    compare_tree(a, b, None)
}

fn compare_tree(a: &Path, b: &Path, imported_data: Option<&Path>) -> io::Result<bool> {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::MetadataExt;
    let left = fs::symlink_metadata(a)?;
    let right = fs::symlink_metadata(b)?;
    if left.mode() != right.mode() || left.uid() != right.uid() || left.gid() != right.gid() { return Ok(false); }
    if extended_security(a)? != extended_security(b)? { return Ok(false); }
    let names = |path: &Path| -> io::Result<std::collections::BTreeSet<_>> {
        Ok(xattr::list(path)?.filter(|n| !KERNEL_ATTRS.iter().any(|k| n.as_encoded_bytes() == k.as_bytes())).collect())
    };
    let attributes = names(a)?;
    if attributes != names(b)? { return Ok(false); }
    for name in attributes {
        if xattr::get(a, &name)? != xattr::get(b, &name)? { return Ok(false); }
    }
    if left.is_symlink() { return Ok(fs::read_link(a)? == fs::read_link(b)?); }
    if left.is_file() {
        if left.len() != right.len() { return Ok(false); }
        let digest = |path: &Path| -> io::Result<_> {
            let mut hash = Sha256::new();
            io::copy(&mut fs::File::open(path)?, &mut hash)?;
            Ok(hash.finalize())
        };
        return Ok(digest(a)? == digest(b)?);
    }
    if !left.is_dir() { return Err(io::Error::other("Unsupported file in previous store")); }
    let names = |path: &Path| -> io::Result<std::collections::BTreeSet<_>> {
        fs::read_dir(path)?.map(|e| e.map(|e| e.file_name())).collect()
    };
    let entries = names(a)?;
    if imported_data.is_none() && entries != names(b)? { return Ok(false); }
    for name in entries {
        let mut dest = b.join(&name);
        if imported_data == Some(a) && name == "devdock-settings.json" && !dest.try_exists()? {
            dest = b.join("hunt-settings.json");
        }
        match compare_tree(&a.join(name), &dest, imported_data) {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

pub(crate) fn rename_exclusive(old: &Path, new: &Path) -> io::Result<()> {
    let from = CString::new(old.as_os_str().as_bytes())?;
    let to = CString::new(new.as_os_str().as_bytes())?;
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn verified_copy(old: &Path, copy: &Path) -> io::Result<()> {
    let status = std::process::Command::new("/usr/bin/ditto").arg(old).arg(copy).status()?;
    if !status.success() || !same_tree(old, copy)? {
        return Err(io::Error::other(format!("Could not verify copy of {}", old.display())));
    }
    Ok(())
}

fn copy_store(old: &Path, new: &Path, quiet: &impl Fn() -> io::Result<()>) -> io::Result<bool> {
    let meta = match fs::symlink_metadata(old) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    quiet()?;
    if meta.is_symlink() { return Err(io::Error::other(format!("Unexpected link at {}", old.display()))); }
    let stage = tempfile::tempdir_in(new.parent().unwrap())?;
    if !new.try_exists()? {
        // ditto preserves ACLs, resource forks, xattrs and links in the WebKit store.
        let copy = stage.path().join("copy");
        verified_copy(old, &copy)?;
        quiet()?;
        rename_exclusive(&copy, new)?;
    }
    if !same_tree(old, new)? {
        return Err(io::Error::other(format!("{} and {} differ. Keeping both stores", old.display(), new.display())));
    }
    quiet()?;
    // Detach the verified source atomically before deleting its contents.
    rename_exclusive(old, &stage.path().join("retired"))?;
    stage.close()?;
    Ok(true)
}

// Keep disposable fixtures outside every live desktop store.
pub fn demo_paths(home: &Path, data: Option<PathBuf>, settings: Option<PathBuf>) -> io::Result<(PathBuf, PathBuf)> {
    let isolated = || io::Error::other("Set HUNT_DATA to a disposable directory for demo mode");
    let data = data.ok_or_else(isolated)?.canonicalize()?;
    if !data.is_dir() { return Err(isolated()); }
    for name in ["DevDock", "Hunt", "Hunt Recovery"] {
        let store = home.join("Library/Application Support").join(name);
        if store.try_exists()? {
            let store = store.canonicalize()?;
            if data.starts_with(&store) || store.starts_with(&data) { return Err(isolated()); }
        }
    }
    let settings = settings.unwrap_or_else(|| data.join("hunt-settings.json"));
    let parent = settings.parent().ok_or_else(isolated)?.canonicalize()?;
    if !parent.starts_with(&data) || settings.is_symlink() { return Err(isolated()); }
    Ok((data, settings))
}

fn default_data(home: &Path, data: Option<&Path>) -> bool {
    let support = home.join("Library/Application Support");
    data.is_none_or(|p| p == support.join("DevDock") || p == support.join("Hunt"))
}

static WARNINGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn warn(message: String) {
    eprintln!("Hunt migration: {message}");
    WARNINGS.lock().unwrap().push(message);
}

pub static RECOVERY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn warnings() -> Vec<String> {
    WARNINGS.lock().unwrap().clone()
}

// Keep the unverified stores available for the next launch. The dashboard can
// still open and retain changes made during recovery in a separate directory.
pub fn startup_paths(home: &Path, data: Option<PathBuf>, settings: Option<PathBuf>,
    quiet: impl Fn() -> io::Result<()>) -> (PathBuf, PathBuf, bool) {
    match paths(home, data.clone(), settings.clone(), quiet) {
        Ok((data, settings)) => (data, settings, true),
        Err(e) => {
            // Keep working from the untouched DevDock store; the move retries next launch.
            // Prefer a Hunt store the user already has, else the untouched DevDock one.
            let support = home.join("Library/Application Support");
            if data.is_none() && e.kind() != io::ErrorKind::WouldBlock {
                for (dir, file) in [("Hunt", "hunt-settings.json"), ("DevDock", "devdock-settings.json")] {
                    let store = support.join(dir);
                    if store.is_dir() {
                        warn(format!("{e}. Using {} until the move can finish.", store.display()));
                        let settings = settings.unwrap_or_else(|| store.join(file));
                        return (store, settings, false);
                    }
                }
            }
            RECOVERY.store(true, std::sync::atomic::Ordering::SeqCst);
            let recovery = home.join("Library/Application Support/Hunt Recovery");
            warn(format!("{e}. Hunt is using {} until the upgrade can finish. Reopen Hunt to retry.", recovery.display()));
            let settings = recovery.join("hunt-settings.json");
            (recovery, settings, false)
        }
    }
}

pub fn paths(
    home: &Path,
    data: Option<PathBuf>,
    settings: Option<PathBuf>,
    quiet: impl Fn() -> io::Result<()>,
) -> io::Result<(PathBuf, PathBuf)> {
    let support = home.join("Library/Application Support");
    let old = support.join("DevDock");
    let default_data = default_data(home, data.as_deref());
    let data = match data.filter(|_| !default_data) {
        Some(data) => data,
        None => {
            let dest = support.join("Hunt");
            recognize_completed_store(&dest, "data", dest.join(UPGRADE_MARKER).is_file())?;
            handoff_store(&old, &dest, "data", &quiet)?;
            retry_data_retirement(&old, &dest, &quiet)?;
            dest
        }
    };
    let settings = match settings {
        Some(file) if default_data && file.starts_with(&old) => data.join(file.strip_prefix(&old).unwrap()),
        Some(file) => file,
        None => {
            let file = data.join("hunt-settings.json");
            let previous = data.join("devdock-settings.json");
            if previous.try_exists()? && !data.join(UPGRADE_MARKER).try_exists()? {
                quiet()?;
                fs::File::create_new(data.join(UPGRADE_MARKER))?;
            }
            copy_store(&previous, &file, &quiet)?;
            file
        }
    };
    usage::migrate(&data, &quiet)?;
    Ok((data, settings))
}

pub fn desktop_stores<S>(home: &Path, data: Option<&Path>, quiet: impl Fn() -> io::Result<()>,
    reserve: impl FnOnce() -> io::Result<S>) -> io::Result<Option<S>> {
    let legacy_data = home.join("Library/Application Support/DevDock");
    let old_webkit = home.join("Library/WebKit").join(OLD_ID);
    let hunt = legacy_data.with_file_name("Hunt");
    let backend = if default_data(home, data) { &hunt } else { data.unwrap() };
    if backend == hunt {
        recognize_completed_store(&hunt, "data", hunt.join(UPGRADE_MARKER).is_file())?;
    }
    // Earlier desktop releases ran job migration only after opening both stores.
    recognize_completed_store(&old_webkit.with_file_name("com.hunt.desktop"), "webkit",
        backend.join(UPGRADE_MARKER).is_file() && backend.join(".hunt-jobs-migrated").symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == 0))?;
    let migrating = (default_data(home, data) && store_pending(&legacy_data, "data")?)
        || store_pending(&old_webkit, "webkit")?;
    let socket = reserve();
    let socket = if migrating { quiet()?; Some(socket?) } else { socket.ok() };
    webkit(home, quiet)?;
    Ok(socket)
}

fn recognize_completed_store(dest: &Path, kind: &str, previously_opened: bool) -> io::Result<()> {
    let parent = dest.parent().unwrap();
    let done = parent.join(format!(".hunt-{kind}-migrated"));
    if previously_opened && dest.is_dir() && !done.try_exists()? &&
        !parent.join(format!(".hunt-{kind}-handoff")).try_exists()? {
        fs::File::create_new(done)?.sync_all()?;
    }
    Ok(())
}

// Hunt can change its copy between launches. Identify the verified source
// by its inode and the change times of its entire tree (including ACL edits,
// replacements and directory entry changes), without following links.
fn source_stamp(old: &Path) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::MetadataExt;
    fn visit(path: &Path, hash: &mut Sha256) -> io::Result<()> {
        let m = fs::symlink_metadata(path)?;
        for n in [m.dev(), m.ino(), m.ctime() as u64, m.ctime_nsec() as u64] {
            hash.update(n.to_be_bytes());
        }
        if m.is_dir() {
            let entries: std::collections::BTreeSet<_> = fs::read_dir(path)?.map(|e| e.map(|e| e.path())).collect::<io::Result<_>>()?;
            for entry in entries { visit(&entry, hash)?; }
        }
        Ok(())
    }
    let mut hash = Sha256::new();
    visit(old, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn retry_data_retirement(old: &Path, dest: &Path, quiet: &impl Fn() -> io::Result<()>) -> io::Result<()> {
    let parent = old.parent().unwrap();
    let done = parent.join(".hunt-data-migrated");
    if !old.symlink_metadata().is_ok_and(|m| m.is_dir()) || !dest.symlink_metadata().is_ok_and(|m| m.is_dir()) { return Ok(()); }
    let previous = fs::read_to_string(&done)?;
    if previous == "retired" { return Ok(()); }
    let stamp = source_stamp(old)?;
    if previous != stamp {
        // Earlier builds used an empty completion marker even if DevDock
        // still held the source. Verify every old entry before claiming it.
        if !compare_tree(old, dest, Some(old))? || source_stamp(old)? != stamp { return Ok(()); }
        fs::write(&done, &stamp)?;
    }
    if source_stamp(old)? != stamp { return Ok(()); }
    if let Err(e) = quiet() {
        warn(format!("Keeping {} until DevDock quits: {e}", old.display()));
        return Ok(());
    }
    let stage = tempfile::tempdir_in(parent)?;
    rename_exclusive(old, &stage.path().join("retired"))?;
    fs::write(done, "retired")?;
    stage.close()
}

fn store_pending(old: &Path, kind: &str) -> io::Result<bool> {
    let parent = old.parent().unwrap();
    Ok(!parent.join(format!(".hunt-{kind}-migrated")).try_exists()? &&
        (old.try_exists()? || parent.join(format!(".hunt-{kind}-handoff")).try_exists()?))
}

// The intent outlives retirement. Promoting it to a receipt lets the other app
// create a fresh store without making it part of a subsequent upgrade.
fn handoff_store(old: &Path, dest: &Path, kind: &str, quiet: &impl Fn() -> io::Result<()>) -> io::Result<()> {
    let parent = dest.parent().unwrap();
    let done = parent.join(format!(".hunt-{kind}-migrated"));
    if !store_pending(old, kind)? { return Ok(()); }
    quiet()?;
    let intent = parent.join(format!(".hunt-{kind}-handoff"));
    if !intent.try_exists()? { fs::File::create_new(&intent)?.sync_all()?; }
    copy_store(old, dest, quiet)?;
    if !dest.is_dir() { return Err(io::Error::other(format!("Missing store at {}", dest.display()))); }
    if kind == "data" && !dest.join(UPGRADE_MARKER).try_exists()? {
        fs::File::create_new(dest.join(UPGRADE_MARKER))?.sync_all()?;
    }
    if kind == "data" { fs::write(&intent, "retired")?; }
    rename_exclusive(&intent, &done)?;
    fs::File::open(parent)?.sync_all()
}

fn webkit(home: &Path, quiet: impl Fn() -> io::Result<()>) -> io::Result<()> {
    let webkit = home.join("Library/WebKit");
    handoff_store(&webkit.join(OLD_ID), &webkit.join("com.hunt.desktop"), "webkit", &quiet)?;
    Ok(())
}

// Service Management scopes mainApp to its caller. Run the status and retirement
// requests from the nested, separately signed app with the previous identifier.
pub fn login_item(resources: &Path, data: &Path) -> Result<(), String> {
    if !data.join(UPGRADE_MARKER).is_file() {
        return Ok(());
    }
    let done = data.join(".hunt-login-migrated");
    if done.is_file() {
        return Ok(());
    }
    let Some(contents) = resources.parent().filter(|p| p.ends_with("Contents")) else {
        return Ok(());
    };
    let helper = contents.join("Helpers/LoginMigration.app/Contents/MacOS/login-migration");
    let invoke = |arg: &str| {
        let output = std::process::Command::new(&helper)
            .arg(arg)
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    migrate_registration(invoke, crate::mac::launch_at_login, || {
        crate::mac::set_launch_at_login(true)
    })?;
    fs::write(done, []).map_err(|e| e.to_string())
}

fn migrate_registration(
    invoke: impl Fn(&str) -> Result<String, String>,
    enabled: impl Fn() -> bool,
    register: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    match invoke("status")?.as_str() {
        "enabled" => {
            if !enabled() {
                register()?;
            }
            if !enabled() {
                return Err("Hunt needs login item approval".into());
            }
            invoke("unregister")?;
            if invoke("status")? != "unregistered" {
                return Err("Previous registration is still enabled".into());
            }
        }
        "unregistered" => {}
        status => return Err(format!("Previous login item status: {status}")),
    }
    Ok(())
}

// Previous Tauri single-instance clients contact this socket before trying the HTTP port.
const OLD_SOCKET: &str = "/tmp/com_devdock_desktop_si.sock";
static SOCKET_INODE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

pub fn release_socket() {
    use std::os::unix::fs::MetadataExt;
    if let Ok(meta) = fs::symlink_metadata(OLD_SOCKET) {
        if SOCKET_INODE.get() == Some(&meta.ino()) {
            let _ = fs::remove_file(OLD_SOCKET);
        }
    }
}

pub fn wake_previous() -> bool {
    use std::os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    };
    fs::symlink_metadata(OLD_SOCKET)
        .is_ok_and(|s| s.file_type().is_socket() && s.uid() == unsafe { libc::geteuid() })
        && UnixStream::connect(OLD_SOCKET).is_ok()
}

pub fn reserve_previous_socket() -> io::Result<UnixListener> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    if let Ok(meta) = fs::symlink_metadata(OLD_SOCKET) {
        if !meta.file_type().is_socket() || meta.uid() != unsafe { libc::geteuid() } || wake_previous() {
            return Err(io::Error::other("Previous instance socket is in use"));
        }
        fs::remove_file(OLD_SOCKET)?;
    }
    let listener = UnixListener::bind(OLD_SOCKET)?;
    let _ = SOCKET_INODE.set(fs::symlink_metadata(OLD_SOCKET)?.ino());
    fs::set_permissions(OLD_SOCKET, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub fn listen_for_previous(listener: UnixListener, reopen: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        use std::io::Read;
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            // Allow the short argv handoff to finish before closing. Never act on its contents.
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(1)));
            let _ = std::io::copy(&mut (&mut stream).take(64 * 1024), &mut std::io::sink());
            reopen();
        }
    });
}

pub fn expired_cookie(port: u16) -> String {
    format!("devdock-{port}=; Max-Age=0; Path=/; HttpOnly; SameSite=Strict")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_agent_runners_can_survive_shared_store_migration() {
        let argv = |args: &[&str]| args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!uses_store(Some(&argv(&["/Applications/DevDock.app/Contents/MacOS/DevDock", "run-agent", "/tmp/run 1"]))));
        for args in [vec!["DevDock"], vec!["DevDock", "serve"], vec!["DevDock", "--flag", "run-agent"]] {
            assert!(uses_store(Some(&argv(&args))));
        }
        assert!(uses_store(None));
    }

    #[test]
    fn old_login_item_retires_only_after_new_registration_is_enabled() {
        use std::cell::Cell;
        let old = Cell::new(true);
        let new = Cell::new(false);
        let invoke = |cmd: &str| {
            if cmd == "unregister" {
                assert!(new.get());
                old.set(false);
            }
            Ok(if old.get() { "enabled" } else { "unregistered" }.into())
        };
        assert!(migrate_registration(invoke, || false, || Ok(())).is_err());
        assert!(old.get());
        migrate_registration(
            invoke,
            || new.get(),
            || {
                new.set(true);
                Ok(())
            },
        )
        .unwrap();
        assert!(!old.get());
        migrate_registration(invoke, || false, || panic!("re-enabled after retirement")).unwrap();
    }

    #[test]
    fn existing_store_with_different_acl_or_extra_attribute_is_retained() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let new = root.path().join("new");
        fs::write(&old, b"private key").unwrap();
        fs::write(&new, b"private key").unwrap();
        xattr::set(&new, "com.hunt.test", b"extra").unwrap();
        assert!(copy_store(&old, &new, &|| Ok(())).is_err());
        xattr::remove(&new, "com.hunt.test").unwrap();
        let add_acl = |p: &Path| assert!(std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow read"]).arg(p).status().unwrap().success());
        add_acl(&new);
        assert!(copy_store(&old, &new, &|| Ok(())).is_err());
        assert_eq!(fs::read(&old).unwrap(), b"private key");
        add_acl(&old);
        assert!(copy_store(&old, &new, &|| Ok(())).unwrap());
        assert!(!old.exists());
    }

    #[test]
    fn live_process_at_retirement_keeps_both_verified_copies() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("old");
        let b = root.path().join("new");
        fs::write(&a, b"settings").unwrap();
        let checks = std::cell::Cell::new(0);
        let guard = || {
            checks.set(checks.get() + 1);
            if checks.get() == 3 { Err(io::Error::other("previous process launched")) } else { Ok(()) }
        };
        assert!(copy_store(&a, &b, &guard).is_err());
        assert!(same_tree(&a, &b).unwrap());
        copy_store(&a, &b, &|| Ok(())).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read(b).unwrap(), b"settings");
    }

    #[test]
    fn later_launch_retires_previously_imported_data_after_devdock_quits() {
        let home = tempfile::tempdir().unwrap();
        let support = home.path().join("Library/Application Support");
        let old = support.join("DevDock");
        let hunt = support.join("Hunt");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("devdock-settings.json"), b"settings").unwrap();
        fs::write(old.join("master-key.pem"), b"paired").unwrap();
        verified_copy(&old, &hunt).unwrap();
        fs::rename(hunt.join("devdock-settings.json"), hunt.join("hunt-settings.json")).unwrap();
        fs::write(hunt.join(UPGRADE_MARKER), []).unwrap();
        fs::write(hunt.join("new-file"), b"from Hunt").unwrap();
        let launch = |busy| startup_paths(home.path(), None, None, || {
            if busy { Err(io::Error::other("DevDock is shutting down")) } else { Ok(()) }
        });
        assert_eq!(launch(true).0, hunt);
        assert!(old.exists());
        fs::write(hunt.join("hunt-settings.json"), b"updated in Hunt").unwrap();
        assert_eq!(launch(false).0, hunt);
        assert_eq!(fs::read(hunt.join("hunt-settings.json")).unwrap(), b"updated in Hunt");
        assert!(!old.exists());
        assert_eq!(fs::read(hunt.join("master-key.pem")).unwrap(), b"paired");
        assert_eq!(fs::read(hunt.join("new-file")).unwrap(), b"from Hunt");
    }

    #[test]
    fn demo_requires_its_own_directory_and_leaves_legacy_data_in_place() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let old = home.join("Library/Application Support/DevDock");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("master-key.pem"), b"original").unwrap();
        let demo = tempfile::tempdir_in(home).unwrap();
        assert!(demo_paths(home, None, None).is_err());
        assert!(demo_paths(home, Some(old.clone()), None).is_err());
        assert!(demo_paths(home, Some(home.into()), Some(old.join("settings.json"))).is_err());
        assert!(demo_paths(home, Some(demo.path().into()), Some(old.join("settings.json"))).is_err());
        let (data, settings) = demo_paths(home, Some(demo.path().into()), None).unwrap();
        assert_eq!(settings, data.join("hunt-settings.json"));
        assert!(data.read_dir().unwrap().next().is_none());
        assert_eq!(fs::read(old.join("master-key.pem")).unwrap(), b"original");
        assert!(!old.with_file_name("Hunt").exists());
    }

    #[test]
    fn demo_rejects_recovery_store_and_overlapping_paths() {
        let home = tempfile::tempdir().unwrap();
        let recovery = home.path().join("Library/Application Support/Hunt Recovery");
        let nested = recovery.join("nested");
        fs::create_dir_all(&nested).unwrap();
        let settings = recovery.join("hunt-settings.json");
        fs::write(&settings, b"recovery settings").unwrap();
        let alias = home.path().join("alias");
        std::os::unix::fs::symlink(&recovery, &alias).unwrap();
        for path in [&recovery, &nested, recovery.parent().unwrap(), &alias] {
            assert!(demo_paths(home.path(), Some(path.to_owned()), None).is_err());
        }
        assert_eq!(fs::read(settings).unwrap(), b"recovery settings");
    }

    #[test]
    fn desktop_with_custom_backend_preserves_the_default_webkit_store() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let webkit_dir = home.join("Library/WebKit");
        let old = webkit_dir.join(OLD_ID);
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("preferences"), b"previous").unwrap();
        let custom = home.join("other-backend");
        let no_socket = || Err::<(), _>(io::Error::other("socket in use"));
        assert!(desktop_stores(home, Some(&custom), || Ok(()), no_socket).is_err());
        assert!(old.exists());
        desktop_stores(home, Some(&custom), || Ok(()), || Ok(())).unwrap();
        let (data, _) = paths(home, Some(custom.clone()), None, || Ok(())).unwrap();
        assert_eq!(data, custom);
        assert!(!old.exists());
        desktop_stores(home, None, || Ok(()), no_socket).unwrap();
        assert_eq!(fs::read(webkit_dir.join("com.hunt.desktop/preferences")).unwrap(), b"previous");
    }

    #[test]
    fn conflicted_migration_keeps_using_hunt_without_changing_either_store() {
        let home = tempfile::tempdir().unwrap();
        let support = home.path().join("Library/Application Support");
        for name in ["Hunt", "DevDock"] {
            fs::create_dir_all(support.join(name)).unwrap();
            fs::write(support.join(name).join("key"), name).unwrap();
        }
        let (data, settings, complete) = startup_paths(home.path(), None, None, || Ok(()));
        assert!(!complete);
        assert_eq!(data, support.join("Hunt"));
        assert_eq!(settings, data.join("hunt-settings.json"));
        assert!(warnings().iter().any(|msg| msg.contains(data.to_str().unwrap())));
        for name in ["Hunt", "DevDock"] {
            assert_eq!(fs::read_to_string(support.join(name).join("key")).unwrap(), name);
        }
    }

    #[test]
    fn unfinished_move_keeps_using_devdock_data_and_busy_app_gets_recovery() {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join("Library/Application Support/DevDock");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("machines.json"), "[1]").unwrap();
        let failing = || Err(io::Error::other("copy could not be verified"));
        let (data, settings, complete) = startup_paths(home.path(), None, None, failing);
        assert!(!complete);
        assert_eq!((data.clone(), settings), (old.clone(), old.join("devdock-settings.json")));
        assert_eq!(fs::read_to_string(data.join("machines.json")).unwrap(), "[1]");
        let busy = || Err(io::Error::new(io::ErrorKind::WouldBlock, "Quit DevDock before opening Hunt"));
        let (data, _, _) = startup_paths(home.path(), None, None, busy);
        assert!(data.ends_with("Hunt Recovery"));
    }

    #[test]
    fn earlier_desktop_completion_is_recognized_but_an_open_intent_still_conflicts() {
        let home = tempfile::tempdir().unwrap();
        let support = home.path().join("Library/Application Support");
        let webkit = home.path().join("Library/WebKit");
        for (parent, name) in [(&support, "Hunt"), (&support, "DevDock"), (&webkit, OLD_ID), (&webkit, "com.hunt.desktop")] {
            fs::create_dir_all(parent.join(name)).unwrap();
            fs::write(parent.join(name).join("identity"), name).unwrap();
        }
        for marker in [UPGRADE_MARKER, ".hunt-jobs-migrated"] {
            fs::write(support.join("Hunt").join(marker), []).unwrap();
        }
        fs::write(support.join(".hunt-data-handoff"), []).unwrap();
        assert!(paths(home.path(), None, None, || Ok(())).is_err());
        fs::remove_file(support.join(".hunt-data-handoff")).unwrap();
        desktop_stores(home.path(), None, || panic!("reopened a completed store"), || Ok(())).unwrap();
        let (data, _) = paths(home.path(), None, None, || Ok(())).unwrap();
        assert_eq!(fs::read(data.join("identity")).unwrap(), b"Hunt");
        assert_eq!(fs::read(support.join("DevDock/identity")).unwrap(), b"DevDock");
        assert_eq!(fs::read(webkit.join(OLD_ID).join("identity")).unwrap(), OLD_ID.as_bytes());
    }

    #[test]
    fn explicit_hunt_default_reserves_socket_and_moves_the_old_identity() {
        let home = tempfile::tempdir().unwrap();
        let support = home.path().join("Library/Application Support");
        let old = support.join("DevDock");
        let hunt = support.join("Hunt");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("master-key.pem"), b"paired").unwrap();
        assert!(desktop_stores(home.path(), Some(&hunt), || Ok(()),
            || Err::<(), _>(io::Error::other("busy"))).is_err());
        let (dest, _) = paths(home.path(), Some(hunt.clone()), None, || Ok(())).unwrap();
        assert_eq!(dest, hunt);
        assert_eq!(fs::read(dest.join("master-key.pem")).unwrap(), b"paired");
        assert!(!old.exists());
    }

    #[test]
    fn data_move_resumes_without_overwriting_either_copy() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap().join("home");
        let parent = home.join("Library/Application Support");
        let old = parent.join("DevDock");
        let new = parent.join("Hunt");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("devdock-settings.json"), b"settings").unwrap();
        fs::write(old.join("master-key.pem"), b"key").unwrap();
        let web = home.join("Library/WebKit").join(OLD_ID);
        fs::create_dir_all(&web).unwrap();
        fs::write(web.join("store"), b"session").unwrap();
        let busy = || Err(io::Error::other("DevDock running on another port"));
        assert!(webkit(&home, busy).is_err());
        assert!(paths(&home, None, None, busy).is_err());
        assert!(web.exists() && old.exists() && !new.exists());
        webkit(&home, || Ok(())).unwrap();
        assert_eq!(fs::read(web.with_file_name("com.hunt.desktop").join("store")).unwrap(), b"session");
        for _ in 0..2 {
            let (data, settings) = paths(&home, None, None, || Ok(())).unwrap();
            assert_eq!(fs::read(settings).unwrap(), b"settings");
            assert_eq!(fs::read(data.join("master-key.pem")).unwrap(), b"key");
            assert!(!old.exists());
        }
        fs::create_dir(&old).unwrap();
        fs::write(old.join("master-key.pem"), b"other").unwrap();
        fs::create_dir(&web).unwrap();
        fs::write(web.join("store"), b"second session").unwrap();
        desktop_stores(&home, None, busy, || Err::<(), _>(io::Error::other("busy"))).unwrap();
        paths(&home, None, None, busy).unwrap();
        assert_eq!(fs::read(web.join("store")).unwrap(), b"second session");
        assert_eq!(fs::read(web.with_file_name("com.hunt.desktop").join("store")).unwrap(), b"session");
        assert_eq!(fs::read(old.join("master-key.pem")).unwrap(), b"other");
        assert_eq!(fs::read(new.join("master-key.pem")).unwrap(), b"key");
    }
}
