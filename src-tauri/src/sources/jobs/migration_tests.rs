use super::*;

#[test]
fn migration_preserves_schedule_and_retries_conflicts() {
    let (j, data, calls, cron) = fake("rename", "# keep\n#devdock-off# @daily echo  old\n", "");
    let label = format!("{OLD_PREFIX}sync");
    let dir = j.home.join("Library/LaunchAgents");
    let source = dir.join(format!("{label}.plist"));
    let dest = dir.join("dev.hunt.sync.plist");
    let mut dict = plist::Dictionary::new();
    for (k, v) in [("Label", label.as_str()), ("Program", "/usr/bin/true"), ("StandardOutPath", "/custom/old.log")] {
        dict.insert(k.into(), v.into());
    }
    dict.insert("StartInterval".into(), 300i64.into());
    plist::to_file_binary(&source, &dict).unwrap();
    std::fs::write(&dest, "keep").unwrap();
    j.migrate(&data);
    assert!(source.exists());
    assert_eq!(std::fs::read(&dest).unwrap(), b"keep");
    std::fs::remove_file(&dest).unwrap();
    j.migrate(&data);
    j.migrate(&data);
    assert!(!source.exists());
    dict.insert("Label".into(), "dev.hunt.sync".into());
    assert_eq!(plist::Value::from_file(dest).unwrap(), plist::Value::Dictionary(dict));
    let calls = calls.lock().unwrap();
    let bootstrap = calls.iter().position(|s| s.contains(" bootstrap ")).unwrap();
    let bootout = calls.iter().position(|s| s.contains(" bootout ")).unwrap();
    assert!(bootout < bootstrap);
    assert_eq!(calls.iter().filter(|s| s.contains(" bootstrap ")).count(), 1);
    assert_eq!(*cron.lock().unwrap(), format!("# keep\n{OFF}@daily echo  old\n"));
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn migration_rejects_foreign_loaded_label_and_resumes_failed_bootstrap() {
    let (mut jobs, data, calls, _) = fake("foreign", "", "");
    let dir = jobs.home.join("Library/LaunchAgents");
    let source = dir.join("dev.devdock.sync.plist");
    let dest = dir.join("dev.hunt.sync.plist");
    let mut dict = plist::Dictionary::new();
    dict.insert("Label".into(), "dev.devdock.sync".into());
    dict.insert("StartInterval".into(), 300i64.into());
    plist::to_file_xml(&source, &dict).unwrap();
    let phase = Arc::new(Mutex::new(0));
    let mode = phase.clone();
    let runner = jobs.runner;
    jobs.runner = Box::new(move |file, args, stdin| {
        let mut out = runner(file, args, stdin);
        match (*mode.lock().unwrap(), args.first()) {
            (0, Some(&"list")) => out.stdout.push_str("-\t0\tdev.hunt.sync\n"),
            (0, Some(&"print")) if args[1].ends_with("/dev.hunt.sync") =>
                out.stdout = "path = /Library/LaunchAgents/foreign.plist".into(),
            (1, Some(&"bootstrap")) => out.code = 1,
            (2, Some(&"list")) => out.stdout = "PID\tStatus\tLabel\n".into(),
            _ => {}
        }
        out
    });
    jobs.migrate(&data);
    assert!(source.exists() && !dest.exists());
    assert!(!calls.lock().unwrap().iter().any(|s| s.contains(" enable ") || s.contains(" disable ")));
    *phase.lock().unwrap() = 1;
    jobs.migrate(&data);
    assert!(!source.exists() && dest.exists() && source.with_extension("handoff").exists());
    let backups = migration_backups(&data).unwrap();
    assert_eq!(backups.len(), 1);
    let backup = &backups[0].1;
    assert!(backup.file_name().unwrap().to_str().unwrap().starts_with("migration.dev.hunt.sync."));
    assert_eq!(std::fs::read(backup).unwrap(), std::fs::read(source.with_extension("handoff")).unwrap());
    *phase.lock().unwrap() = 2;
    jobs.migrate(&data);
    assert!(dest.exists() && data.join(".hunt-jobs-migrated").exists());
    assert!(!source.with_extension("handoff").exists() && !backup.exists());
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn migrating_an_unloaded_job_preserves_its_session_state() {
    let (mut jobs, data, calls, _) = fake("unloaded", "", "");
    let dir = jobs.home.join("Library/LaunchAgents");
    let source = dir.join("dev.devdock.sync.plist");
    let mut dict = plist::Dictionary::new();
    dict.insert("Label".into(), "dev.devdock.sync".into());
    dict.insert("StartInterval".into(), 60i64.into());
    plist::to_file_xml(&source, &dict).unwrap();
    let runner = jobs.runner;
    jobs.runner = Box::new(move |file, args, stdin| {
        let mut out = runner(file, args, stdin);
        if args.first() == Some(&"list") { out.stdout = "PID\tStatus\tLabel\n".into(); }
        out
    });
    jobs.migrate(&data);
    assert!(dir.join("dev.hunt.sync.plist").is_file() && !source.exists());
    assert!(data.join(".hunt-jobs-migrated").is_file());
    assert!(!calls.lock().unwrap().iter().any(|s| s.contains(" bootstrap ") || s.contains(" bootout ")));
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn migration_defers_active_and_login_jobs_until_launchd_loads_the_replacement() {
    for (tag, trigger, pid) in [("login", Some("RunAtLoad"), "-"),
        ("keep", Some("KeepAlive"), "-"), ("busy", None, "123"), ("late", None, "-")] {
        let (mut jobs, data, calls, _) = fake(tag, "", "");
        let dir = jobs.home.join("Library/LaunchAgents");
        let source = dir.join("dev.devdock.sync.plist");
        let dest = dir.join("dev.hunt.sync.plist");
        let mut dict = plist::Dictionary::new();
        dict.insert("Label".into(), "dev.devdock.sync".into());
        dict.insert("Program".into(), "/usr/bin/false".into());
        if let Some(key) = trigger { dict.insert(key.into(), true.into()); }
        if tag == "late" { dict.insert("StartInterval".into(), 60i64.into()); }
        plist::to_file_xml(&source, &dict).unwrap();
        let state = Arc::new(Mutex::new(format!("{pid}\t0\tdev.devdock.sync")));
        let list = state.clone();
        let published = dest.clone();
        let first_published_list = Mutex::new(true);
        let old_disabled = Mutex::new(false);
        let runner = jobs.runner;
        jobs.runner = Box::new(move |file, args, stdin| {
            let mut out = runner(file, args, stdin);
            match args.first() {
                Some(&"list") if tag == "late" && published.exists() && std::mem::take(&mut *first_published_list.lock().unwrap()) =>
                    out.stdout = "PID\tStatus\tLabel\n42\t0\tdev.devdock.sync".into(),
                Some(&"list") => out.stdout = format!("PID\tStatus\tLabel\n{}", list.lock().unwrap()),
                Some(&"disable") if args[1].ends_with("/dev.devdock.sync") => *old_disabled.lock().unwrap() = true,
                Some(&"print-disabled") if *old_disabled.lock().unwrap() => out.stdout = "\"dev.devdock.sync\" => disabled".into(),
                _ => {}
            }
            out
        });
        jobs.migrate(&data);
        assert!(source.with_extension("handoff").exists() && !source.exists() && dest.exists() && !data.join(".hunt-jobs-migrated").exists());
        assert!(calls.lock().unwrap().iter().any(|s| s.ends_with(&format!("disable {}/dev.devdock.sync", domain()))));
        let scan = || launchd_jobs(&jobs.home, &data, &HashMap::new(), &mut Cache::new(), &HashSet::new());
        let row = scan().into_iter().find(|j| j["label"] == "dev.hunt.sync").unwrap();
        assert_eq!(row["pendingHandoff"], true);
        let action = json!({ "id": row["id"], "enable": true, "command": "test" });
        *jobs.last.lock().unwrap() = vec![row];
        let count = calls.lock().unwrap().len();
        assert!(jobs.toggle(&data, &action).is_err());
        assert!(jobs.delete(&data, &action).is_err());
        assert!(jobs.save(&data, &action).is_err());
        assert!(jobs.run_now(&data, &action).is_err());
        assert!(jobs.bulk(&data, &json!({ "op": "delete", "ids": [action["id"]] })).is_err());
        assert_eq!(calls.lock().unwrap().len(), count);
        // A second app start in this login, then a new login.
        *state.lock().unwrap() = "-\t0\tdev.devdock.sync".into();
        jobs.migrate(&data);
        assert!(source.with_extension("handoff").exists());
        *state.lock().unwrap() = "42\t0\tdev.hunt.sync".into();
        jobs.migrate(&data);
        assert!(!source.exists() && dest.exists() && data.join(".hunt-jobs-migrated").exists());
        assert!(scan().iter().all(|j| j["pendingHandoff"] != true));
        assert!(!calls.lock().unwrap().iter().any(|s| s.contains(" bootout ") || s.contains(" bootstrap ")));
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }
}

#[test]
fn migration_copies_nested_logs_and_retries_without_clobbering() {
    use std::fs;
    use std::os::unix::fs::symlink;
    let (mut jobs, data, calls, _) = fake("logs", "", "");
    let runner = jobs.runner;
    jobs.runner = Box::new(move |file, args, stdin| {
        let mut out = runner(file, args, stdin);
        if args.first() == Some(&"list") { out.stdout = "PID\tStatus\tLabel\n".into(); }
        out
    });
    let dir = jobs.home.join("Library/LaunchAgents");
    let source = dir.join("dev.devdock.sync.plist");
    let old = jobs.home.join("Library/Logs/DevDock");
    let new = jobs.home.join("Library/Logs/Hunt");
    let rel = "daily/stdout.log";
    fs::create_dir_all(old.join("daily")).unwrap();
    fs::create_dir_all(&new).unwrap();
    fs::write(old.join(rel), b"log\0bytes").unwrap();
    fs::write(old.join("unrelated"), b"keep").unwrap();
    let outside = jobs.home.join("elsewhere");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, new.join("daily")).unwrap();
    let mut dict = plist::Dictionary::new();
    dict.insert("Label".into(), "dev.devdock.sync".into());
    dict.insert("RunAtLoad".into(), true.into());
    for (key, name) in [("StandardOutPath", rel), ("StandardErrorPath", "missing/stderr")] {
        dict.insert(key.into(), old.join(name).to_str().unwrap().into());
    }
    plist::to_file_binary(&source, &dict).unwrap();
    jobs.migrate(&data);
    assert!(source.exists() && !outside.join("stdout.log").exists());
    fs::remove_file(new.join("daily")).unwrap();
    fs::create_dir(new.join("daily")).unwrap();
    fs::write(new.join(rel), b"other log").unwrap();
    jobs.migrate(&data);
    assert_eq!(fs::read(new.join(rel)).unwrap(), b"other log");
    assert_eq!(fs::read(old.join(rel)).unwrap(), b"log\0bytes");
    assert!(!data.join(".handoff-dev.devdock.sync").exists() && source.exists());
    guard_handoff(&dir, &data, "dev.devdock.sync").unwrap();
    assert!(!calls.lock().unwrap().iter().any(|s| s.contains(" disable ") || s.contains(" enable ")));
    fs::remove_file(new.join(rel)).unwrap();
    jobs.migrate(&data);
    assert!(data.join(".hunt-jobs-migrated").exists());
    let dest = plist::Value::from_file(dir.join("dev.hunt.sync.plist")).unwrap();
    let dest = dest.as_dictionary().unwrap();
    for (key, name) in [("StandardOutPath", rel), ("StandardErrorPath", "missing/stderr")] {
        assert_eq!(dest[key].as_string(), new.join(name).to_str());
    }
    assert_eq!(fs::read(new.join(rel)).unwrap(), b"log\0bytes");
    assert!(!old.join("daily").exists() && new.join("missing").is_dir());
    assert_eq!(fs::read(old.join("unrelated")).unwrap(), b"keep");
    assert!(!calls.lock().unwrap().iter().any(|c| c.contains(" bootstrap ") || c.contains(" kickstart ")));
    fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn migration_keeps_live_writes_through_deferred_log_handoff() {
    use std::{fs, io::Write};
    let (mut jobs, data, calls, _) = fake("live-logs", "", "");
    let dir = jobs.home.join("Library/LaunchAgents");
    let old = jobs.home.join("Library/Logs/DevDock");
    let new = jobs.home.join("Library/Logs/Hunt");
    fs::create_dir_all(&old).unwrap();
    let mut log = fs::File::create(old.join("combined")).unwrap();
    log.write_all(b"before ").unwrap();
    let mut dict = plist::Dictionary::new();
    dict.insert("Label".into(), "dev.devdock.sync".into());
    dict.insert("RunAtLoad".into(), true.into());
    dict.insert("WorkingDirectory".into(), old.to_str().unwrap().into());
    for field in ["StandardOutPath", "StandardErrorPath"] {
        dict.insert(field.into(), "combined".into());
    }
    plist::to_file_xml(dir.join("dev.devdock.sync.plist"), &dict).unwrap();
    jobs.migrate(&data);
    assert!(dir.join("dev.devdock.sync.handoff").exists() && old.join("combined").is_file());
    log.write_all(b"during ").unwrap();
    let runner = jobs.runner;
    jobs.runner = Box::new(move |file, args, stdin| {
        let mut out = runner(file, args, stdin);
        if args.first() == Some(&"list") { out.stdout = "PID\tStatus\tLabel\n-\t0\tdev.hunt.sync\n".into(); }
        out
    });
    jobs.migrate(&data);
    log.write_all(b"after").unwrap();
    assert_eq!(fs::read(new.join("combined")).unwrap(), b"before during after");
    assert!(old.is_dir() && !old.join("combined").exists(), "the job still uses its working directory");
    assert!(data.join(".hunt-jobs-migrated").is_file());
    assert!(!calls.lock().unwrap().iter().any(|c| c.contains(" bootstrap ") || c.contains(" kickstart ")));
    fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn shared_log_remains_until_the_last_plist_or_pending_job_retires() {
    use std::fs;
    let (jobs, data, _, _) = fake("shared-logs", "", "");
    let dir = jobs.home.join("Library/LaunchAgents");
    let old = jobs.home.join("Library/Logs/DevDock/shared");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, b"shared").unwrap();
    let mut dict = plist::Dictionary::new();
    dict.insert("StandardErrorPath".into(), old.to_str().unwrap().into());
    for name in ["custom.plist", "dev.devdock.other.handoff", "dev.devdock.sync.plist"] {
        dict.insert("Label".into(), name.rsplit_once('.').unwrap().0.into());
        plist::to_file_xml(dir.join(name), &dict).unwrap();
    }
    let source = dir.join("dev.devdock.sync.plist");
    // launchd resolves a relative log against this job's own working directory.
    let mut relative = plist::Dictionary::new();
    relative.insert("Label".into(), "custom".into());
    relative.insert("WorkingDirectory".into(), old.parent().unwrap().to_str().unwrap().into());
    relative.insert("StandardOutPath".into(), "shared".into());
    plist::to_file_xml(dir.join("custom.plist"), &relative).unwrap();
    let malformed = dir.join("unrelated.plist");
    fs::write(&malformed, b"broken").unwrap();
    assert!(jobs.migrate_label(&data, &source, "dev.devdock.sync", "dev.hunt.sync").unwrap());
    assert!(!source.with_extension("handoff").exists());
    guard_handoff(&dir, &data, "dev.hunt.sync").unwrap();
    assert!(crate::migration::warnings().iter().any(|w| w.contains(malformed.to_str().unwrap())));
    fs::remove_file(malformed).unwrap();
    assert_eq!(fs::read(&old).unwrap(), b"shared");
    let logs = crate::migration::job_logs::JobLogs::rewrite(&jobs.home, &mut dict);
    let parked = dir.join("dev.devdock.other.handoff");
    logs.retire(&parked).unwrap();
    assert!(old.exists(), "custom job still needs the log");
    fs::remove_file(dir.join("custom.plist")).unwrap();
    logs.retire(&dir.join("unused.handoff")).unwrap();
    assert!(old.exists(), "parked job still needs the log");
    let unreadable = dir.join("unknown.plist");
    fs::create_dir(&unreadable).unwrap();
    logs.retire(&parked).unwrap();
    assert!(old.exists());
    fs::remove_dir(unreadable).unwrap();
    logs.retire(&parked).unwrap();
    assert!(!old.exists());
    assert_eq!(fs::read(jobs.home.join("Library/Logs/Hunt/shared")).unwrap(), b"shared");
    fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn old_override_is_cleared_only_after_verified_retirement_and_retried() {
    let (mut jobs, data, _, _) = fake("old-override", "", "");
    let dir = jobs.home.join("Library/LaunchAgents");
    let old = dir.join("dev.devdock.sync.plist");
    let dest = dir.join("dev.hunt.sync.plist");
    let mut dict = plist::Dictionary::new();
    dict.insert("Label".into(), "dev.devdock.sync".into());
    plist::to_file_xml(&old, &dict).unwrap();
    let runner = jobs.runner;
    let attempts = Arc::new(Mutex::new(0));
    let seen = attempts.clone();
    let source = old.clone();
    jobs.runner = Box::new(move |file, args, stdin| {
        let mut out = runner(file,args,stdin);
        if args.first() == Some(&"list") { out.stdout = "PID\tStatus\tLabel\n".into(); }
        if args.first() == Some(&"enable") && args[1].ends_with("/dev.devdock.sync") {
            assert!(!source.exists() && dest.is_file() && source.with_extension("handoff").is_file());
            let mut n = seen.lock().unwrap();
            *n += 1;
            if *n == 1 { out.code = 1; }
        }
        out
    });
    jobs.migrate(&data);
    assert!(old.with_extension("handoff").exists() && !data.join(".hunt-jobs-migrated").exists());
    jobs.migrate(&data);
    assert!(!old.with_extension("handoff").exists() && data.join(".hunt-jobs-migrated").is_file());
    assert_eq!(*attempts.lock().unwrap(), 2);
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn previous_completed_handoff_clears_only_its_verified_backup_and_override() {
    use std::fs;
    let (mut jobs, data, calls, _) = fake("prior-cleanup", "", "");
    let dir = jobs.home.join("Library/LaunchAgents");
    let mut original = plist::Dictionary::new();
    original.insert("Label".into(), "dev.devdock.backup".into());
    let mut bytes = Vec::new();
    plist::to_writer_binary(&mut bytes, &original).unwrap();
    backup(&data, "migration.dev.devdock.backup", &bytes).unwrap();
    backup(&data, "launchd.dev.hunt.backup", &bytes).unwrap();
    original.insert("Label".into(), "dev.hunt.backup".into());
    plist::to_file_xml(dir.join("dev.hunt.backup.plist"), &original).unwrap();
    fs::write(data.join(".hunt-jobs-migrated"), []).unwrap();
    let runner = jobs.runner;
    jobs.runner = Box::new(move |f, a, input| {
        let mut out = runner(f, a, input);
        if a.first() == Some(&"list") { out.stdout = "PID\tStatus\tLabel\n".into(); }
        out
    });
    jobs.migrate(&data);
    jobs.migrate(&data);
    assert!(migration_backups(&data).unwrap().is_empty());
    assert_eq!(backups(&data), 1);
    assert_eq!(calls.lock().unwrap().iter().filter(|c| c.ends_with(&format!("enable {}/dev.devdock.backup", domain()))).count(), 1);
    fs::remove_dir_all(data.parent().unwrap()).unwrap();
}
