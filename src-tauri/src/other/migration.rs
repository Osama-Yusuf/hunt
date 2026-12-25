//! Where Hunt keeps its data on this system. The Mac's module of this name also moves what earlier
//! releases left behind; there is no earlier release here, so the rest answers "nothing to move".
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

pub const UPGRADE_MARKER: &str = ".hunt-upgrade";
pub const OLD_TMUX_TARGET: &str = "";
pub static RECOVERY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Names an agent on a server may still go by, and the first bytes of what it signs: every agent expects exactly these
pub const PAIR_DOMAIN: &str = "devdock-pair-v1|";
pub const ACTION_DOMAIN: &str = "devdock-action-v1";
pub const OLD_AGENT: &str = "devdock-agent";
pub fn warnings() -> Vec<String> { vec![] }
pub fn expired_cookie(port: u16) -> String { format!("hunt-old-{port}=; Max-Age=0; Path=/; HttpOnly; SameSite=Strict") }

pub fn var_os(name: &str) -> Option<OsString> { std::env::var_os(name) }
pub fn var(name: &str) -> Result<String, std::env::VarError> { std::env::var(name) }

/// $XDG_DATA_HOME/hunt, or %APPDATA%\Hunt
fn default_data(home: &Path) -> PathBuf {
    let set = |k: &str| var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    if cfg!(windows) { set("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming")).join("Hunt") }
    else { set("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")).join("hunt") }
}

/// The data folder and the settings file, HUNT_DATA and HUNT_SETTINGS first
pub fn paths(home: &Path) -> (PathBuf, PathBuf) {
    let data = var_os("HUNT_DATA").map(PathBuf::from).unwrap_or_else(|| default_data(home));
    let settings = var_os("HUNT_SETTINGS").map(PathBuf::from).unwrap_or_else(|| data.join("hunt-settings.json"));
    (data, settings)
}

/// Demo mode runs only in a folder of its own, never over the real one
pub fn demo_paths(home: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let isolated = || io::Error::other("Set HUNT_DATA to a disposable directory for demo mode");
    let (data, settings) = paths(home);
    if var_os("HUNT_DATA").is_none() || !data.is_dir() || !settings.starts_with(&data) { return Err(isolated()); }
    if let Ok(real) = default_data(home).canonicalize() {
        let data = data.canonicalize()?;
        if data.starts_with(&real) || real.starts_with(&data) { return Err(isolated()); }
    }
    Ok((data, settings))
}
