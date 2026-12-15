//! Migrate only stdout/stderr files named in the parked job's original plist.
use std::os::unix::fs::MetadataExt;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

pub(crate) struct JobLogs {
    home: PathBuf,
    old: PathBuf,
    new: PathBuf,
    files: Vec<PathBuf>,
}

// launchd resolves relative paths from the job's working directory.
fn working_directory(dict: &plist::Dictionary) -> &Path {
    Path::new(dict.get("WorkingDirectory").and_then(plist::Value::as_string).unwrap_or("/"))
}

impl JobLogs {
    pub(crate) fn rewrite(home: &Path, dict: &mut plist::Dictionary) -> Self {
        let old = home.join("Library/Logs/DevDock");
        let new = home.join("Library/Logs/Hunt");
        let mut files = Vec::new();
        for field in ["StandardOutPath", "StandardErrorPath"] {
            let Some(path) = dict.get(field).and_then(plist::Value::as_string) else {
                continue;
            };
            let resolved = working_directory(dict).join(path);
            let Ok(rel) = resolved.strip_prefix(&old) else {
                continue;
            };
            if rel.as_os_str().is_empty()
                || !rel.components().all(|c| matches!(c, Component::Normal(_)))
            {
                continue;
            }
            let rel = rel.to_owned();
            dict.insert(field.into(), new.join(&rel).to_str().unwrap().into());
            if !files.contains(&rel) {
                files.push(rel);
            }
        }
        Self {
            home: home.into(),
            old,
            new,
            files,
        }
    }

    // Inspect each component before using it, including missing destination directories.
    fn directories(&self, dir: &Path, create: bool) -> io::Result<()> {
        let mut path = self.home.clone();
        for name in dir.strip_prefix(&self.home).unwrap() {
            path.push(name);
            match path.symlink_metadata() {
                Ok(m) if m.is_dir() => {}
                Ok(_) => {
                    return Err(io::Error::other(format!(
                        "Expected log directory at {}",
                        path.display()
                    )));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if !create {
                        break;
                    }
                    fs::create_dir(&path)?;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub(crate) fn stage(&self, loaded: bool) -> io::Result<()> {
        for rel in &self.files {
            let old = self.old.join(rel);
            let new = self.new.join(rel);
            self.directories(old.parent().unwrap(), false)?;
            let parent = new.parent().unwrap();
            self.directories(parent, true)?;
            let dest = regular_file(&new)?;
            let Some(source) = regular_file(&old)? else {
                continue;
            };
            if dest.is_none() {
                // Another job may share this file, even when this label is unloaded.
                // A linked copy retains any writes through already-open descriptors.
                match fs::hard_link(&old, &new) {
                    Ok(()) => {}
                    Err(e) if !loaded && e.raw_os_error() == Some(libc::EXDEV) => {
                        let stage = tempfile::tempdir_in(parent)?;
                        let copy = stage.path().join("log");
                        super::verified_copy(&old, &copy)?;
                        fs::File::open(&copy)?.sync_all()?;
                        super::rename_exclusive(&copy, &new)?;
                    }
                    Err(e) => return Err(e),
                }
            }
            verify_log(&old, &new, &source)?;
            fs::File::open(&new)?.sync_all()?;
            fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    }

    // An unloaded custom job still needs its pathname on its next start.
    // Parked originals describe jobs whose replacements may not be live yet.
    fn references(&self, parked: &Path) -> io::Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        for dir in [parked.parent().unwrap(), Path::new("/Library/LaunchAgents"), Path::new("/Library/LaunchDaemons")] {
            let entries = match fs::read_dir(dir) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                entries => entries?,
            };
            for entry in entries {
                let path = entry?.path();
                if path == parked || !path.extension().is_some_and(|ext| ext == "plist" || ext == "handoff") { continue; }
                if !fs::metadata(&path)?.is_file() {
                    return Err(io::Error::other(format!("Expected a plist file at {}", path.display())));
                }
                let plist = plist::Value::from_file(&path)
                    .map_err(|e| io::Error::other(format!("Could not check log references in {}: {e}", path.display())))?;
                if let Some(dict) = plist.as_dictionary() {
                    let cwd = working_directory(dict);
                    paths.push(cwd.canonicalize().unwrap_or_else(|_| cwd.to_owned()));
                    for field in ["StandardOutPath", "StandardErrorPath"] {
                        if let Some(value) = dict.get(field).and_then(plist::Value::as_string) {
                            let log = cwd.join(value);
                            paths.push(log.canonicalize().unwrap_or(log));
                        }
                    }
                }
            }
        }
        Ok(paths)
    }

    pub(crate) fn retire(&self, parked: &Path) -> io::Result<()> {
        if self.files.is_empty() { return Ok(()); }
        let referenced = match self.references(parked) {
            Ok(paths) => paths,
            Err(e) => {
                super::warn(format!("Keeping the previous log paths for {} because log references could not be checked: {e}", parked.display()));
                return Ok(());
            }
        };
        for rel in &self.files {
            let old = self.old.join(rel);
            let new = self.new.join(rel);
            self.directories(old.parent().unwrap(), false)?;
            self.directories(new.parent().unwrap(), false)?;
            if referenced.contains(&old) { continue; }
            if let Some(source) = regular_file(&old)? {
                verify_log(&old, &new, &source)?;
                fs::remove_file(&old)?;
            }
            for dir in old
                .parent()
                .unwrap()
                .ancestors()
                .take_while(|d| d.starts_with(&self.old))
            {
                if referenced.iter().any(|path| path.starts_with(dir)) { break; }
                match fs::remove_dir(dir) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => break,
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }
}

fn regular_file(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() => Ok(Some(m)),
        Ok(_) => Err(io::Error::other(format!(
            "Expected regular log file at {}",
            path.display()
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn verify_log(old: &Path, new: &Path, source: &fs::Metadata) -> io::Result<()> {
    if let Some(dest) = regular_file(new)? {
        if (source.dev(), source.ino()) == (dest.dev(), dest.ino()) || super::same_tree(old, new)? {
            return Ok(());
        }
    }
    Err(io::Error::other(format!(
        "Conflicting log at {}. Keeping both logs",
        new.display()
    )))
}
