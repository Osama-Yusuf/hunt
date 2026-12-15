//! One-time rewrite before the usage recorder opens the migrated data directory.
use super::OLD_ID;
use serde_json::{Map, Value};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const NEW_ID: &str = "com.hunt.desktop";

fn app_path<'a>(key: &'a str, id: &str) -> Option<&'a str> {
    let path = key.strip_prefix("a:")?.strip_prefix(id)?;
    (path.is_empty() || path.starts_with('/')).then_some(path)
}

fn renamed(key: &str) -> Option<String> {
    app_path(key, OLD_ID).map(|path| format!("a:{NEW_ID}{path}"))
}

fn keys(bytes: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let mut entries: Map<String, Value> = serde_json::from_slice(bytes)?;
    let moves: Vec<_> = entries
        .keys()
        .filter_map(|k| Some((k.clone(), renamed(k)?)))
        .collect();
    let mut changed = !moves.is_empty();
    for (old, new) in moves {
        let previous = entries.remove(&old).unwrap();
        if let Some(current) = entries.get_mut(&new) {
            let (old_fields, new_fields) = previous
                .as_object()
                .zip(current.as_object_mut())
                .ok_or_else(|| io::Error::other("Cannot merge usage key metadata"))?;
            for (key, value) in old_fields {
                new_fields.entry(key).or_insert_with(|| value.clone());
            }
        } else {
            entries.insert(new, previous);
        }
    }
    for (key, meta) in &mut entries {
        if app_path(key, NEW_ID).is_some() && meta["bundleId"] == OLD_ID {
            meta["bundleId"] = NEW_ID.into();
            changed = true;
        }
    }
    if changed {
        Ok(Some(serde_json::to_vec(&entries)?))
    } else {
        Ok(None)
    }
}

fn merge_row(current: &mut Value, old: &Value) -> io::Result<()> {
    let invalid = || io::Error::other("Cannot merge usage measurements");
    let a = current.as_array_mut().ok_or_else(invalid)?;
    let b = old.as_array().ok_or_else(invalid)?;
    if a.len() != 7 || b.len() != 7 {
        return Err(invalid());
    }
    for (x, y) in a[1..].iter_mut().zip(&b[1..]) {
        let sum = x.as_f64().ok_or_else(invalid)? + y.as_f64().ok_or_else(invalid)?;
        *x = serde_json::Number::from_f64(sum)
            .ok_or_else(invalid)?
            .into();
    }
    Ok(())
}

fn minutes(bytes: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let mut output = Vec::new();
    let mut changed = false;
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        // The recorder tolerates truncated lines after a crash. Preserve them verbatim.
        let mut minute: Value = match serde_json::from_slice(line) {
            Ok(v) => v,
            Err(_) => {
                output.extend_from_slice(line);
                continue;
            }
        };
        let mut moved = false;
        if let Some(rows) = minute.get_mut("g").and_then(Value::as_array_mut) {
            let mut i = 0;
            while i < rows.len() {
                let Some(new) = rows[i][0].as_str().and_then(renamed) else {
                    i += 1;
                    continue;
                };
                if let Some(j) = rows.iter().position(|r| r[0] == new) {
                    let old = rows.remove(i);
                    merge_row(&mut rows[if j > i { j - 1 } else { j }], &old)?;
                } else {
                    rows[i][0] = new.into();
                    i += 1;
                }
                moved = true;
            }
        }
        if moved {
            serde_json::to_writer(&mut output, &minute)?;
            if line.ends_with(b"\n") {
                output.push(b'\n');
            }
            changed = true;
        } else {
            output.extend_from_slice(line);
        }
    }
    Ok(changed.then_some(output))
}

fn rewrite(
    path: &Path,
    recover_index: bool,
    transform: fn(&[u8]) -> io::Result<Option<Vec<u8>>>,
    quiet: &impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let metadata = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    if !metadata.is_file() {
        return Err(io::Error::other(format!(
            "Expected regular file at {}",
            path.display()
        )));
    }
    let before = fs::read(path)?;
    let after = match transform(&before) {
        Ok(Some(after)) => after,
        Ok(None) => return Ok(()),
        Err(e) if recover_index => {
            let parent = path.parent().unwrap();
            let dir = tempfile::Builder::new().prefix("usage-recovery-").tempdir_in(parent)?.keep();
            let backup = dir.join("usage-keys.json");
            super::copy_store(path, &backup, &|| {
                quiet()?;
                if fs::read(path)? != before { return Err(io::Error::other("Usage index changed during recovery")); }
                Ok(())
            })?;
            super::warn(format!("Could not read the usage index ({e}). Its original bytes are saved at {}.", backup.display()));
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let parent = path.parent().unwrap();
    let stage = tempfile::tempdir_in(parent)?;
    let copy = stage.path().join("usage");
    // Preserve ACLs, extended attributes and mode on the replacement inode.
    super::verified_copy(path, &copy)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&copy)?;
    file.write_all(&after)?;
    file.sync_all()?;
    quiet()?;
    if fs::read(&copy)? != after || fs::read(path)? != before {
        return Err(io::Error::other(format!(
            "Usage changed during migration of {}",
            path.display()
        )));
    }
    fs::rename(copy, path)?;
    fs::File::open(parent)?.sync_all()
}

pub(super) fn migrate(data: &Path, quiet: &impl Fn() -> io::Result<()>) -> io::Result<()> {
    let done = data.join(".hunt-usage-migrated");
    if done.try_exists()? {
        return Ok(());
    }
    let key_file = data.join("usage-keys.json");
    let history = data.join("usage.jsonl");
    if !key_file.try_exists()? && !history.try_exists()? {
        return Ok(());
    }
    quiet()?;
    rewrite(&key_file, true, keys, quiet)?;
    rewrite(&history, false, minutes, quiet)?;
    fs::File::create_new(done)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn damaged_index_is_saved_before_the_recorder_can_replace_it() {
        for bytes in [b"".as_slice(), b"{\"a\":"] {
            let home = tempfile::tempdir().unwrap();
            let data = home.path().join("custom");
            fs::create_dir(&data).unwrap();
            let index = data.join("usage-keys.json");
            fs::write(&index, bytes).unwrap();
            let (active, _, ready) = crate::migration::startup_paths(home.path(), Some(data.clone()), None, || Ok(()));
            assert!(ready && active == data && data.join(".hunt-usage-migrated").exists());
            fs::write(&index, b"{}").unwrap();
            let dir = fs::read_dir(&data).unwrap().map(|e| e.unwrap().path()).find(|p| p.is_dir()).unwrap();
            assert_eq!(fs::read(dir.join("usage-keys.json")).unwrap(), bytes);
            assert!(crate::migration::warnings().iter().any(|m| m.contains(dir.to_str().unwrap())));
        }
    }

    #[test]
    fn migrates_usage_files_through_data_handoff_and_merges_each_minute() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap().join("home");
        let old_data = home.join("Library/Application Support/DevDock");
        fs::create_dir_all(&old_data).unwrap();
        let old = "a:com.devdock.desktop/Applications/Hunt.app";
        let new = "a:com.hunt.desktop/Applications/Hunt.app";
        let other = "a:com.devdock.desktop.helper/Applications/Helper.app";
        let distinct = "a:com.devdock.desktop/Volumes/Other/Hunt.app";
        let keys = json!({old: {"bundleId": OLD_ID, "hasIcon": true, "name": "earlier"},
            new: {"bundleId": OLD_ID, "name": "Hunt"}, other: {"note": OLD_ID}, distinct: {"bundleId": OLD_ID}});
        fs::write(old_data.join("usage-keys.json"), keys.to_string()).unwrap();
        let minute = json!({"t": 17, "g": [[old,1,2,3,4,5,6], [other,7,0,0,0,0,0], [new,2,3,4,5,6,7]], "note": OLD_ID});
        let last = json!({"t": 18, "g": [[old,1,2,3,4,5,6]]});
        let history = format!("partial\n{minute}\n{last}");
        fs::write(old_data.join("usage.jsonl"), history).unwrap();
        let (data, _) = crate::migration::paths(&home, None, None, || Ok(())).unwrap();
        let entries: Value =
            serde_json::from_slice(&fs::read(data.join("usage-keys.json")).unwrap()).unwrap();
        assert_eq!(entries.as_object().unwrap().len(), 3);
        assert_eq!(
            entries[new],
            json!({"bundleId": NEW_ID, "name": "Hunt", "hasIcon": true})
        );
        assert_eq!(entries[other], keys[other]);
        assert_eq!(
            entries["a:com.hunt.desktop/Volumes/Other/Hunt.app"]["bundleId"],
            NEW_ID
        );
        let path = data.join("usage.jsonl");
        let history = fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = history.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "partial");
        assert!(lines[1].starts_with(r#"{"t":17,"#));
        let merged: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(merged["note"], OLD_ID);
        assert_eq!(
            merged["g"],
            json!([[other, 7, 0, 0, 0, 0, 0], [new, 3., 5., 7., 9., 11., 13.]])
        );
        assert_eq!(
            serde_json::from_str::<Value>(lines[2]).unwrap()["g"][0],
            json!([new, 1, 2, 3, 4, 5, 6])
        );
        let inode = path.metadata().unwrap().ino();
        crate::migration::paths(&home, None, None, || Ok(())).unwrap();
        assert_eq!(path.metadata().unwrap().ino(), inode);
    }

    #[test]
    fn interrupted_usage_rewrite_keeps_original_and_resumes_between_files() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("custom");
        fs::create_dir(&data).unwrap();
        let keys = data.join("usage-keys.json");
        let log = data.join("usage.jsonl");
        let old = format!("a:{OLD_ID}/A");
        fs::write(
            &keys,
            json!({old.clone(): {"bundleId": OLD_ID}}).to_string(),
        )
        .unwrap();
        let original = json!({"t": 1, "g": [[old,1,1,1,1,1,1]]}).to_string();
        fs::write(&log, &original).unwrap();
        // Hold the old inode open across the rename to check atomic replacement.
        let old_keys = fs::File::open(&keys).unwrap();
        let guard = || {
            if keys.metadata()?.ino() != old_keys.metadata()?.ino() {
                Err(io::Error::other("previous app reopened"))
            } else {
                Ok(())
            }
        };
        assert!(crate::migration::paths(home.path(), Some(data.clone()), None, guard).is_err());
        assert_eq!(fs::read_to_string(&log).unwrap(), original);
        assert!(!data.join(".hunt-usage-migrated").exists());
        let key_inode = keys.metadata().unwrap().ino();
        crate::migration::paths(home.path(), Some(data), None, || Ok(())).unwrap();
        assert_eq!(keys.metadata().unwrap().ino(), key_inode);
        assert!(
            fs::read_to_string(log)
                .unwrap()
                .contains("a:com.hunt.desktop/A")
        );
    }
}
