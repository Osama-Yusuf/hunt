//! Names that shipped in earlier desktop releases.
pub const UPGRADE_MARKER: &str = ".hunt-upgrade";

use std::{
    ffi::{CString, OsString},
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

// Older agents sign these v1 domains. Keep the bytes stable for both generations.
pub const PAIR_DOMAIN: &str = "devdock-pair-v1|";
pub const ACTION_DOMAIN: &str = "devdock-action-v1";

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

// RENAME_EXCL also protects a destination created by another starting instance.
fn move_missing(old: &Path, new: &Path) -> io::Result<()> {
    match fs::symlink_metadata(old) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(_) => {}
    }
    let from = CString::new(old.as_os_str().as_bytes())?;
    let to = CString::new(new.as_os_str().as_bytes())?;
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::AlreadyExists {
            eprintln!("Using {} and keeping {}", new.display(), old.display());
        } else if e.kind() != io::ErrorKind::NotFound || !new.try_exists()? {
            return Err(e);
        }
    }
    Ok(())
}

pub fn paths(
    home: &Path,
    data: Option<PathBuf>,
    settings: Option<PathBuf>,
) -> io::Result<(PathBuf, PathBuf)> {
    let support = home.join("Library/Application Support");
    let old = support.join("DevDock");
    let default_data = data.as_ref().is_none_or(|path| path == &old);
    let data = match data.filter(|_| !default_data) {
        Some(data) => data,
        None => {
            let dest = support.join("Hunt");
            if old.is_dir() {
                let marker_dir = if dest.is_dir() { &dest } else { &old };
                fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(marker_dir.join(UPGRADE_MARKER))?;
            }
            move_missing(&old, &dest)?;
            dest
        }
    };
    let settings = match settings {
        Some(file) if default_data && !old.try_exists()? && file.starts_with(&old) => {
            data.join(file.strip_prefix(&old).unwrap())
        }
        Some(file) => file,
        None => {
            let file = data.join("hunt-settings.json");
            let previous = data.join("devdock-settings.json");
            if previous.try_exists()? && !data.join(UPGRADE_MARKER).try_exists()? {
                fs::File::create_new(data.join(UPGRADE_MARKER))?;
            }
            move_missing(&previous, &file)?;
            file
        }
    };
    Ok((data, settings))
}

pub fn webkit(home: &Path) -> io::Result<()> {
    let webkit = home.join("Library/WebKit");
    move_missing(&webkit.join(OLD_ID), &webkit.join("com.hunt.desktop"))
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

pub fn listen_for_previous(reopen: impl Fn() + Send + 'static) {
    use std::os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::UnixListener,
    };
    if let Ok(meta) = fs::symlink_metadata(OLD_SOCKET) {
        if !meta.file_type().is_socket()
            || meta.uid() != unsafe { libc::geteuid() }
            || wake_previous()
        {
            return;
        }
        // A crashed legacy process can leave its socket behind.
        if fs::remove_file(OLD_SOCKET).is_err() {
            return;
        }
    }
    let Ok(listener) = UnixListener::bind(OLD_SOCKET) else {
        return;
    };
    if let Ok(meta) = fs::symlink_metadata(OLD_SOCKET) {
        let _ = SOCKET_INODE.set(meta.ino());
    }
    if fs::set_permissions(OLD_SOCKET, fs::Permissions::from_mode(0o600)).is_err() {
        return;
    }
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
    fn data_move_resumes_without_overwriting_either_copy() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap().join("home");
        let parent = home.join("Library/Application Support");
        let old = parent.join("DevDock");
        let new = parent.join("Hunt");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("devdock-settings.json"), b"settings").unwrap();
        fs::write(old.join("master-key.pem"), b"key").unwrap();
        // Crash immediately after the atomic directory move.
        fs::rename(&old, &new).unwrap();
        for _ in 0..2 {
            let (data, settings) = paths(&home, None, None).unwrap();
            assert_eq!(fs::read(settings).unwrap(), b"settings");
            assert_eq!(fs::read(data.join("master-key.pem")).unwrap(), b"key");
            assert!(!old.exists());
        }
        fs::create_dir(&old).unwrap();
        fs::write(old.join("master-key.pem"), b"other").unwrap();
        paths(&home, None, None).unwrap();
        assert_eq!(fs::read(old.join("master-key.pem")).unwrap(), b"other");
        assert_eq!(fs::read(new.join("master-key.pem")).unwrap(), b"key");
    }
}
