//! Protects paths and handles staged deletion and moves to the Trash.
use crate::util::home;
use crate::walk::MARKERS;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) fn legacy_staging(name: &str) -> bool {
    name.strip_prefix('.').and_then(|s| s.strip_suffix(".hunt-deleting").or_else(|| s.strip_suffix(crate::migration::OLD_DELETE_SUFFIX))).is_some_and(|s| !s.is_empty())
}

pub(super) fn project_still_there(p: &Path) -> bool {
    p.parent().is_some_and(|d| MARKERS.iter().any(|m| d.join(m).exists()))
}

/// The one check every delete and trash goes through: inside your home folder, not one of the
/// folders macOS or you rely on, and no symlink anywhere on the way there
pub fn safe(path: &str, data: &Path) -> Result<PathBuf, String> {
    let h = home();
    let p = PathBuf::from(path);
    if !p.is_absolute() || path.contains("/..") || path.contains("/./") || path.chars().any(|c| c.is_control()) { return Err("Not a plain path".into()); }
    if std::fs::symlink_metadata(&p).is_err() { return Err("It's gone".into()); }
    let real = p.parent().and_then(|d| d.canonicalize().ok()).map(|d| d.join(p.file_name().unwrap_or_default()));
    if real.as_deref() != Some(&p) { return Err("It's behind a link; open it in Finder instead".into()); }
    let rel = p.strip_prefix(&h).map_err(|_| "Only things in your home folder".to_string())?;
    // a volume mounted inside home (a VM's share, a disk image) isn't yours to clean from here
    use std::os::unix::fs::MetadataExt;
    if std::fs::symlink_metadata(&p).map(|m| m.dev()).ok() != std::fs::metadata(&h).map(|m| m.dev()).ok() { return Err("That's on another disk".into()); }
    // APFS ignores case, so ~/library/caches is ~/Library/Caches
    let r = rel.to_string_lossy().to_lowercase();
    let lower = |x: &&str| x.to_lowercase();
    if r.is_empty() || PROTECT.iter().map(lower).any(|x| r == x) || PROTECT_UNDER.iter().map(lower).any(|x| r == x || r.starts_with(&format!("{x}/")))
        || p.to_string_lossy().to_lowercase().starts_with(&data.to_string_lossy().to_lowercase()) {
        return Err("macOS or your apps rely on that folder".into());
    }
    super::volumes::mounted_inside(&p)?;
    Ok(p)
}
const PROTECT: [&str; 22] = [
    "Desktop", "Documents", "Downloads", "Library", "Pictures", "Movies", "Music", "Public", "Applications", ".Trash", ".config", ".local", ".cache",
    "Library/Application Support", "Library/Preferences", "Library/Caches", "Library/Developer", "Library/Containers", "Library/Group Containers", "Library/LaunchAgents", "Library/Fonts", "Library/Developer/Xcode",
];
const PROTECT_UNDER: [&str; 9] = ["Library/Keychains", ".ssh", ".gnupg", "Library/Mobile Documents", "Library/CloudStorage", "Library/Mail", "Library/Messages", "Library/Accounts", "Library/Cookies"];

/// Renamed out of the way first: if Hunt stops halfway, the project sees its build folder
/// gone (one install brings it back), never a half-deleted one that breaks in odd ways
pub(super) fn delete(p: &Path) -> std::io::Result<()> {
    delete_with(p, remove_staged)
}

pub(super) fn remove_staged(tmp: &Path) -> std::io::Result<()> {
    if tmp.symlink_metadata()?.is_dir() { std::fs::remove_dir_all(tmp) }
    else { std::fs::remove_file(tmp) }
}

pub(super) fn delete_with(p: &Path, remove: impl FnOnce(&Path) -> std::io::Result<()>) -> std::io::Result<()> {
    super::volumes::mounted_inside(p).map_err(std::io::Error::other)?;
    // Only the first clean in each parent needs to look for earlier sessions' staging.
    static CHECKED: std::sync::LazyLock<Mutex<std::collections::HashSet<PathBuf>>> =
        std::sync::LazyLock::new(Mutex::default);
    let (tmp, check_parent) = {
        let mut checked = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = stage_delete(p)?;
        let parent = p.parent().filter(|dir| checked.insert(dir.to_path_buf()));
        (tmp, parent)
    };
    if let Some(parent) = check_parent { reclaim_staging(parent); }
    remove(&tmp).inspect_err(|_| {
        if rename_exclusive(&tmp, p).is_ok() { let _ = xattr::remove(p, STAGING_ATTR); }
    })
}

/// JetBrains IDEs and Android Studio keep Local History, the only undo for work not in git, in their caches
pub(super) const HISTORY: &str = "LocalHistory";

/// Every Local History folder below `dir`
pub(super) fn histories(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = vec![];
    if dir.symlink_metadata()?.is_symlink() { return Ok(out); } // only the link goes, nothing behind it
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        if !e.file_type()?.is_dir() { continue; }
        if e.file_name() == HISTORY { out.push(e.path()); } else { out.extend(histories(&e.path())?); }
    }
    Ok(out)
}

/// `delete`, around the folders in `kept`. `gone` lists what went, also when it stops halfway
pub(super) fn delete_around(p: &Path, kept: &[PathBuf], gone: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if kept.iter().any(|k| k == p) { return Ok(()); }
    if !kept.iter().any(|k| k.starts_with(p)) { delete(p)?; gone.push(p.into()); return Ok(()); }
    let inside = std::fs::read_dir(p)?.map(|e| e.map(|e| e.path())).collect::<Result<Vec<_>, _>>()?;
    inside.iter().try_for_each(|e| delete_around(e, kept, gone))
}

pub(super) const STAGING_ATTR: &str = "com.hunt.staging";

fn reclaim_staging(parent: &Path) {
    let Ok(entries) = std::fs::read_dir(parent) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let (original, suffix, attr) = if let Some((base, tail)) = name.rsplit_once(".hunt-deleting-") {
            (base, tail, STAGING_ATTR)
        } else if let Some((base, tail)) = name.rsplit_once(crate::migration::OLD_STAGING_PREFIX) {
            (base, tail, crate::migration::OLD_STAGING_ATTR)
        } else { continue };
        let Some((pid, serial)) = suffix.split_once('-') else { continue };
        if !original.starts_with('.') || original.len() < 2 || serial.parse::<u64>().is_err() { continue; }
        let Some(owner) = pid.parse::<i32>().ok().filter(|p| *p > 0) else { continue };
        // Another Hunt instance can still be removing or rolling back this directory.
        if unsafe { libc::kill(owner, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) { continue; }
        if entry.file_type().is_ok_and(|t| t.is_dir()) &&
            xattr::get(entry.path(), attr).ok().flatten().as_deref() == Some(b"1") && super::volumes::mounted_inside(&entry.path()).is_ok() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub(super) fn stage_delete(p: &Path) -> std::io::Result<PathBuf> {
    stage_delete_with(p, |tmp| xattr::set(tmp, STAGING_ATTR, b"1"))
}

pub(super) fn stage_delete_with(p: &Path, tag: impl Fn(&Path) -> std::io::Result<()>) -> std::io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = p.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "Missing file name"))?.to_string_lossy();
    loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = p.with_file_name(format!(".{name}.hunt-deleting-{}-{id}", std::process::id()));
        match rename_exclusive(p, &tmp) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            result => result?,
        }
        // Only directories are reclaimable. xattr::set operates on the entry itself
        // (no symlink following). A volume without xattrs can still delete it.
        if tmp.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            let _ = tag(&tmp);
        }
        return Ok(tmp);
    }
}

pub(super) fn rename_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    rename_exclusive_with(from, to, native_rename_exclusive)
}

pub(super) fn rename_exclusive_with(from: &Path, to: &Path, rename: impl FnOnce(&Path, &Path) -> std::io::Result<()>) -> std::io::Result<()> {
    use std::io::ErrorKind;
    match rename(from, to) {
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) => {}
        result => return result,
    }
    match std::fs::symlink_metadata(to) {
        Ok(_) => Err(ErrorKind::AlreadyExists.into()),
        // ponytail: on filesystems without exclusive rename, a destination created
        // between this check and rename can be replaced.
        Err(e) if e.kind() == ErrorKind::NotFound => std::fs::rename(from, to),
        Err(e) => Err(e),
    }
}

fn native_rename_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn trash(p: &Path) -> Result<String, String> {
    // a test's fixture has a Trash of its own: macOS would use the real one whatever HOME says
    if crate::migration::var_os("HUNT_STORAGE_ROOT").is_some() {
        let dir = home().join(".Trash");
        let to = dir.join(p.file_name().unwrap_or_default());
        return std::fs::create_dir_all(&dir).and_then(|()| rename_exclusive(p, &to)).map(|()| to.to_string_lossy().into_owned()).map_err(|e| format!("Couldn't move it to the Trash: {e}"));
    }
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy()));
    let mut out = None;
    NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, Some(&mut out))
        .map_err(|e| format!("Couldn't move it to the Trash: {}", e.localizedDescription()))?;
    Ok(out.and_then(|u| u.path()).map(|s| s.to_string()).unwrap_or_default())
}
