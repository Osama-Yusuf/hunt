use super::*;
use super::super::recipes::{job_path, line, nvm_tool, Built};

/// Each recipe with parameters it takes
fn all() -> Vec<(&'static str, Value)> {
    vec![
        ("folder", json!({ "dir": "~/Downloads", "days": 30 })), ("screenshots", json!({ "dir": "~/Desktop", "days": 14 })), ("xcode", json!({ "days": 30 })),
        ("pnpm", json!({})), ("npm", json!({ "what": "tidy" })), ("uv", json!({})), ("go", json!({ "what": "all" })), ("brew-clean", json!({ "days": 30 })),
        ("cargo", json!({ "dir": "~/Projects", "days": 30 })), ("docker", json!({ "days": 14, "what": "all" })), ("simulators", json!({})),
        ("brew-update", json!({ "what": "tools" })), ("git-fetch", json!({ "dir": "~/Projects" })), ("backup", json!({ "from": "~/Documents", "to": "~/Backups/Documents" })),
        ("zip", json!({ "from": "~/Documents", "to": "~/Backups", "keep": 7 })), ("brewfile", json!({ "to": "~/Backups" })),
        ("site", json!({ "url": "https://example.com" })), ("cert", json!({ "host": "example.com", "days": 14 })), ("awake", json!({ "hours": 8, "what": "system" })),
    ]
}

/// home() is read once per process, so each test runs again in a child whose HOME and HUNT_STORAGE_ROOT are a
/// fixture. true: this is that child
fn isolated(test: &str) -> bool {
    if std::env::var("HUNT_RECIPE_TEST").as_deref() == Ok(test) {
        assert_eq!(crate::util::home(), PathBuf::from(std::env::var("HUNT_STORAGE_ROOT").unwrap()).join("home"));
        return true;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for d in ["home", "tmp"] { std::fs::create_dir(root.join(d)).unwrap(); }
    let o = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("sources::jobs::tests::recipe_tests::{test}"), "--nocapture"])
        .env_clear().env("HOME", root.join("home")).env("TMPDIR", root.join("tmp")).env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HUNT_STORAGE_ROOT", &root).env("HUNT_RECIPE_TEST", test).current_dir(&root).output().unwrap();
    let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success() && out.contains("1 passed"), "{out}");
    false
}

/// A temp home with stub tools that log their arguments; `trash` moves into <home>/.Trash. Nothing real is reachable
fn setup(tag: &str) -> (Jobs, PathBuf, Calls, Arc<Mutex<String>>, PathBuf) {
    let (j, data, calls, cron) = fake(tag, "", "");
    let root = data.parent().unwrap().canonicalize().unwrap();
    let real = crate::util::home().canonicalize().unwrap();
    assert!(root.starts_with(std::env::temp_dir().canonicalize().unwrap()) && j.home.starts_with(&root) && !real.starts_with(&j.home) && !j.home.starts_with(&real), "abort: not a temp home");
    let (bins, log) = (root.join("bin"), root.join("stub.log"));
    std::fs::create_dir_all(&bins).unwrap();
    for t in ["pnpm", "npm", "uv", "go", "brew", "cargo", "docker", "git", "xcrun", "trash"] {
        let does = if t == "trash" { r#"mkdir -p "$HOME/.Trash"; shift; exec /bin/mv "$@" "$HOME/.Trash/""# } else { "" };
        std::fs::write(bins.join(t), format!("#!/bin/sh\nfor a; do printf '%s|' \"$a\"; done | sed \"s/^/${{0##*/}} /\" >> '{}'; echo >> '{}'\n{does}\n", log.display(), log.display())).unwrap();
        std::fs::set_permissions(bins.join(t), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    for d in ["Downloads", "Desktop", "Documents", "Projects", "Library/Developer/Xcode/DerivedData", "Library/Developer/CoreSimulator"] { std::fs::create_dir_all(j.home.join(d)).unwrap(); }
    (Jobs { bins: Some(bins), tryer: Arc::new(real_try), ..j }, data, calls, cron, log)
}

fn touch(p: &Path) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, "x").unwrap(); }

/// Run a built command as the job would, in the temp home. `%` never needs cron here
fn go(j: &Jobs, cmd: &str) -> Out {
    let (s, _) = j.try_script(&json!({ "command": cmd, "advanced": { "timeout": 60, "cwd": j.home } })).unwrap();
    real_try(&s, 60)
}

#[test]
fn every_recipe_builds_a_line_both_schedulers_can_carry() {
    if !isolated("every_recipe_builds_a_line_both_schedulers_can_carry") { return; }
    let (j, data, _, _, _) = setup("rcall");
    for (id, p) in all() {
        let b = j.recipe(id, &p, false).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(b.missing.is_empty() && !b.command.contains('\n') && !b.command.replace(" container rm ", "").contains(" rm ") && !b.command.contains("/rm "), "{id}: {}", b.command);
        let c = j.recipe_check(&json!({ "id": id, "params": p, "scheduler": "launchd" }), false).unwrap();
        // the temp folder's own path is long: a real home fits (asserted on the demo's)
        assert_eq!(c["command"], b.command, "{id}");
        let demo = j.recipe_check(&json!({ "id": id, "params": p, "scheduler": "cron" }), true).unwrap_or_else(|e| panic!("{id} on cron: {e}"));
        assert!(demo["command"].as_str().unwrap().contains("/Library/Logs/Hunt/dev.hunt.job.log"), "{id}");
        for part in [&b.command, &b.dry] {
            let o = real_run("/bin/sh", &["-n", "-c", part], None);
            assert_eq!(o.code, 0, "{id} doesn't parse: {part}\n{}", o.stderr);
        }
    }
    // a tool that isn't there is named, and no job is made
    std::fs::remove_file(j.bins.as_ref().unwrap().join("uv")).unwrap();
    assert_eq!(j.recipe("uv", &json!({}), false).unwrap().missing, ["uv"]);
    assert!(j.recipe_missing(false).contains(&"uv"));
    let e = j.create(&data, &json!({ "scheduler": "launchd", "label": "dev.hunt.uv", "schedule": { "RunAtLoad": true }, "recipe": { "id": "uv", "params": {} } })).unwrap_err();
    assert!(e.msg.contains("doesn't have uv"), "{e}");
    assert!(!j.home.join("Library/LaunchAgents/dev.hunt.uv.plist").exists());
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn bad_parameters_and_folders_are_refused() {
    if !isolated("bad_parameters_and_folders_are_refused") { return; }
    let (j, data, _, _, _) = setup("rcbad");
    let h = &j.home;
    std::os::unix::fs::symlink("/etc", h.join("Projects/etc")).unwrap();
    std::os::unix::fs::symlink(h, h.join("Projects/home")).unwrap();
    std::fs::create_dir_all(h.join(".ssh")).unwrap();
    let bad = |id: &str, p: Value| assert!(j.recipe(id, &p, false).is_err(), "{id} {p}");
    for dir in ["", "~", "~/", "/", "/etc", "/Volumes", "/System", "~/..", "~/Projects/..", "~/Projects/etc", "~/Projects/home", "~/.ssh", "~/Library", "~/nope", "Downloads", "~/Downloads\n/etc"] {
        bad("folder", json!({ "dir": dir, "days": 30 }));
        bad("screenshots", json!({ "dir": dir, "days": 30 }));
        bad("git-fetch", json!({ "dir": dir }));
        bad("cargo", json!({ "dir": dir, "days": 30 }));
        bad("backup", json!({ "from": dir, "to": "~/Backups" }));
        // a place to save may be new
        if dir != "~/nope" { bad("backup", json!({ "from": "~/Documents", "to": dir })); }
    }
    for dir in ["~/Documents", "~/Desktop"] { bad("folder", json!({ "dir": dir, "days": 30 })); }
    for days in [json!(0), json!(-1), json!(4000), json!("7; rm"), json!(null), json!(1.5)] { bad("folder", json!({ "dir": "~/Downloads", "days": days })); }
    bad("backup", json!({ "from": "~/Documents", "to": "~/Documents/copy" }));
    bad("backup", json!({ "from": "~/Documents", "to": "/Volumes/not connected/x" }));
    bad("zip", json!({ "from": "~/Documents", "to": "~/Documents", "keep": 3 }));
    for u in ["example.com", "file:///etc/passwd", "https://", "javascript:alert(1)", "https://a.com\nx", "-o/tmp/x"] { bad("site", json!({ "url": u })); }
    let site = j.recipe("site", &json!({ "url": "https://me:secret@example.com/x?token=t" }), false).unwrap().command;
    assert_eq!(site.matches("secret").count(), 1, "only curl gets the whole address: {site}");
    for d in ["localhost", "a.com;id", "-x.com", "a.com:99999", "a.com:0", "a b.com", "$(id).com", "https://a.com/path"] { bad("cert", json!({ "host": d, "days": 7 })); }
    bad("npm", json!({ "what": "clean --force; id" }));
    bad("nope", json!({}));
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

/// Names a shell or cron could trip on go through unharmed, for real, with stub tools
#[test]
fn hostile_names_are_only_ever_names() {
    if !isolated("hostile_names_are_only_ever_names") { return; }
    let (j, data, _, _, log) = setup("rchost");
    let h = j.home.clone();
    for name in ["a b", "it's", "say \"hi\"", "$HOME", "$(touch pwned)", "`touch pwned`", "100% done", "a;touch pwned", "-rf", "*", "[ab]?", "~", "\u{e9}\u{4e2d} \u{1f600}"] {
        let from = h.join("Projects").join(name);
        touch(&from.join("sub/file $x 'y'.txt"));
        touch(&from.join("repo '1'/.git/HEAD"));
        touch(&from.join("worktree/.git"));
        let (f, to) = (format!("~/Projects/{name}"), format!("~/Backups/{name}"));
        let run = |id: &str, p: Value| { let c = j.recipe(id, &p, false).unwrap().command; let o = go(&j, &c); assert_eq!(o.code, 0, "{id} {name}: {c}\n{}{}", o.stdout, o.stderr); o };
        run("backup", json!({ "from": f, "to": to }));
        assert!(h.join("Backups").join(name).join("sub/file $x 'y'.txt").exists(), "{name}");
        let o = run("zip", json!({ "from": f, "to": "~/Backups/zip here", "keep": 1 }));
        assert!(Path::new(o.stdout.trim()).is_file() && o.stdout.contains(name), "{name}: {}", o.stdout);
        let _ = std::fs::remove_file(&log);
        run("git-fetch", json!({ "dir": f }));
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().filter(|l| *l == "git fetch|--all|--prune|--quiet|").count(), 2, "{name}");
        // cron stores % as \% and reads it back: what it runs is the same line
        let l = line(&j.recipe("backup", &json!({ "from": f, "to": to }), true).unwrap(), "cron", "dev.hunt.x").unwrap();
        assert!(l.contains(&name.replace('\'', r"'\''")), "{l}");
        let row = parse_crontab(&format!("0 9 * * * {}\n", cron_cmd(&l)));
        assert_eq!(row[0]["program"], json!(l));
    }
    assert!(!h.join("pwned").exists() && !h.join("Projects/pwned").exists());
    // a backslash survives launchd, not cron
    std::fs::create_dir_all(h.join(r"Projects/a\%b")).unwrap();
    let b = j.recipe("git-fetch", &json!({ "dir": r"~/Projects/a\%b" }), false).unwrap();
    assert!(line(&b, "launchd", "x").is_ok() && line(&b, "cron", "x").is_err());
    let long = Built { command: "x".repeat(1000), dry: String::new(), missing: vec![], note: String::new(), path: "/bin".into() };
    assert!(line(&long, "cron", "x").is_err(), "cron cuts long lines");
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

/// A folder that became a link since the job was made is not followed, either way
#[test]
fn a_backup_never_follows_a_swapped_folder() {
    if !isolated("a_backup_never_follows_a_swapped_folder") { return; }
    let (j, data, _, _, _) = setup("rcswap");
    let h = j.home.clone();
    let (from, to, other) = (h.join("Documents"), h.join("Backups/Documents"), h.join("Other"));
    std::fs::write(from.join("notes.txt"), "mine").unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("notes.txt"), "theirs").unwrap();
    let b = j.recipe("backup", &json!({ "from": "~/Documents", "to": "~/Backups/Documents" }), false).unwrap();
    let z = j.recipe("zip", &json!({ "from": "~/Documents", "to": "~/Backups", "keep": 1 }), false).unwrap();
    let o = go(&j, &b.dry);
    assert!(o.code == 0 && o.stdout.contains("notes.txt") && !to.exists(), "a preview makes nothing: {}{}", o.stdout, o.stderr);
    assert_eq!(go(&j, &b.command).code, 0);
    assert_eq!(std::fs::read_to_string(to.join("notes.txt")).unwrap(), "mine");
    for new in ["~/Backups/n1//deep", "~/Backups/n2/./deep/"] {
        let c = j.recipe("backup", &json!({ "from": "~/Documents", "to": new }), false).unwrap().command;
        for _ in 0..2 { let o = go(&j, &c); assert_eq!(o.code, 0, "{new}: {}{}", o.stdout, o.stderr); }
    }
    std::fs::rename(&to, h.join("moved")).unwrap();
    std::os::unix::fs::symlink(&other, &to).unwrap();
    for cmd in [&b.command, &b.dry] { let o = go(&j, cmd); assert!(o.code == 1 && o.stdout.contains("The backup folder moved"), "{}{}", o.stdout, o.stderr); }
    assert_eq!(std::fs::read_to_string(other.join("notes.txt")).unwrap(), "theirs");
    std::fs::remove_file(&to).unwrap();
    std::fs::rename(&from, h.join("Documents2")).unwrap();
    std::os::unix::fs::symlink(&other, &from).unwrap();
    for cmd in [&b.command, &b.dry, &z.command] { let o = go(&j, cmd); assert!(o.code == 1 && o.stdout.contains("The folder moved"), "{}{}", o.stdout, o.stderr); }
    assert!(!to.exists());
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

/// Stop means one window's run: another's goes on, and one still waiting never starts
#[test]
fn stop_only_stops_its_own_run() {
    let started = Mutex::new(false);
    let out = run_try("rc-a", || { *started.lock().unwrap() = true; stop_try("rc-b"); Out { stdout: "a".into(), ..Default::default() } });
    assert!(out.stdout == "a" && *started.lock().unwrap());
    let out = run_try("rc-b", || panic!("stopped while it waited"));
    assert_eq!((out.code, out.stderr.as_str()), (-1, "Stopped"));
}

/// A container made long ago and stopped yesterday stays; Docker itself is a stub
#[test]
fn docker_goes_by_when_a_container_stopped() {
    if !isolated("docker_goes_by_when_a_container_stopped") { return; }
    let (j, data, _, _, log) = setup("rcdocker");
    let day = |n: u32| real_run("/bin/date", &["-u", &format!("-v-{n}d"), "+%Y-%m-%dT%H:%M:%S.123Z"], None).stdout.trim().to_string();
    let stub = j.bins.as_ref().unwrap().join("docker");
    let list = |rows: &str| std::fs::write(&stub, format!("#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$1\" in ps) [ -z '{rows}' ] || echo ids;; inspect) printf '%b' '{rows}';; esac\n", log.display())).unwrap();
    let b = j.recipe("docker", &json!({ "days": 14, "what": "all" }), false).unwrap();
    list(&format!("aaa /old {}\\nbbb /db {}\\nccc /edge {}\\n", day(20), day(1), day(14)));
    let o = go(&j, &b.dry);
    assert!(o.code == 0 && o.stdout.contains("old  stopped ") && !o.stdout.contains("db ") && !o.stdout.contains("edge "), "{}{}", o.stdout, o.stderr);
    assert!(!std::fs::read_to_string(&log).unwrap().contains("rm"), "a preview removes nothing");
    let o = go(&j, &b.command);
    let said = std::fs::read_to_string(&log).unwrap();
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(said.lines().filter(|l| l.starts_with("container")).collect::<Vec<_>>(), ["container rm aaa"], "{said}");
    assert!(said.contains("image prune -f --filter until=336h") && said.contains("builder prune -f --filter until=336h") && !said.contains("system prune"), "{said}");
    // none stopped: the rest is still pruned
    std::fs::remove_file(&log).unwrap();
    list("");
    assert_eq!(go(&j, &b.command).code, 0);
    let said = std::fs::read_to_string(&log).unwrap();
    assert!(!said.contains("inspect") && !said.contains("container rm") && said.contains("builder prune"), "{said}");
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

/// The clean itself, run for real in the temp home against a stub trash
#[test]
fn a_clean_moves_only_old_things_to_the_trash() {
    if !isolated("a_clean_moves_only_old_things_to_the_trash") { return; }
    let (j, data, _, _, _) = setup("rctrash");
    let h = j.home.clone();
    for f in ["old.dmg", "it's 100%.zip", "folder/deep/x", "repo/.git/HEAD", "nested/repo/.git/HEAD", ".hidden"] { touch(&h.join("Downloads").join(f)); }
    std::os::unix::fs::symlink(h.join("Documents"), h.join("Downloads/link")).unwrap();
    touch(&h.join("Documents/keep"));
    let b = j.recipe("folder", &json!({ "dir": "~/Downloads", "days": 30 }), false).unwrap();
    let o = go(&j, &b.dry);
    assert_eq!((o.code, o.stdout.as_str()), (0, ""), "all of it is new: {}", o.stderr);
    assert_eq!(go(&j, &b.command).code, 0, "nothing to do is fine");
    // ctime can't be set back: flip the ages instead, so today's files count as old and nothing counts as new
    let age = |c: &str| c.replace("-ctime +30", "-ctime -1").replace("-ctime -31", "-ctime +31");
    let o = go(&j, &age(&b.dry));
    let mut got: Vec<_> = o.stdout.lines().map(|l| l.rsplit('/').next().unwrap()).collect();
    got.sort();
    assert_eq!(got, ["folder", "it's 100%.zip", "link", "old.dmg"]);
    assert!(h.join("Downloads/old.dmg").exists(), "a dry run moves nothing");
    let o = go(&j, &age(&b.command));
    assert_eq!(o.code, 0, "{}", o.stderr);
    for f in ["old.dmg", "it's 100%.zip", "folder/deep/x"] { assert!(h.join(".Trash").join(f).exists() && !h.join("Downloads").join(f).exists(), "{f}"); }
    for f in ["Downloads/repo/.git/HEAD", "Downloads/nested/repo/.git/HEAD", "Downloads/.hidden", "Documents/keep"] { assert!(h.join(f).exists(), "{f} stays"); }
    // the folder became a repository after the job was made
    touch(&h.join("Downloads/late"));
    std::fs::create_dir(h.join("Downloads/.git")).unwrap();
    let o = go(&j, &age(&b.command));
    assert!(o.code == 1 && o.stdout.contains("git repository") && h.join("Downloads/late").exists(), "{}", o.stdout);
    std::fs::remove_dir(h.join("Downloads/.git")).unwrap();
    // a parent swapped for a link leads somewhere nobody approved
    touch(&h.join("Projects/build/out/late"));
    let moved = j.recipe("folder", &json!({ "dir": "~/Projects/build/out", "days": 30 }), false).unwrap();
    std::fs::rename(h.join("Projects/build"), h.join("Documents/build")).unwrap();
    std::os::unix::fs::symlink(h.join("Documents/build"), h.join("Projects/build")).unwrap();
    let o = go(&j, &age(&moved.command));
    assert!(o.code == 1 && o.stdout.contains("moved") && h.join("Documents/build/out/late").exists(), "{}", o.stdout);
    // one new file inside keeps its folder
    touch(&h.join("Downloads/mixed/new"));
    let mixed = b.dry.replace("-ctime +30", "-ctime -1");
    assert_eq!(go(&j, &mixed).stdout, "", "something inside is newer");
    // a disk mounted in a folder, or a folder that is one: left where it is
    touch(&h.join("Downloads/disk/deep/precious"));
    let mounts = data.parent().unwrap().join("mount");
    std::fs::write(&mounts, format!("#!/bin/sh\necho '/dev/disk9 on {}/Downloads/disk/deep (apfs, local)'\n", h.display())).unwrap();
    std::fs::set_permissions(&mounts, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let fake = age(&b.command).replace("/sbin/mount", &mounts.to_string_lossy());
    assert!(fake.contains(&*mounts.to_string_lossy()), "the recipe looks at what is mounted");
    assert_eq!(go(&j, &fake).code, 0);
    assert!(h.join("Downloads/disk/deep/precious").exists());
    assert_eq!(go(&j, &age(&b.command)).code, 0);
    assert!(h.join(".Trash/disk/deep/precious").exists(), "it goes once the disk is out");
    // screenshots: files by name only
    for f in ["Screenshot 2026-01-01.png", "notes.png", "Screenshot folder/x", "Screenshot plan.pages"] { touch(&h.join("Desktop").join(f)); }
    let b = j.recipe("screenshots", &json!({ "dir": "~/Desktop", "days": 30 }), false).unwrap();
    assert_eq!(go(&j, &age(&b.dry)).stdout.lines().count(), 1);
    // a folder that went away is a failure, not a quiet success
    std::fs::rename(h.join("Desktop"), h.join("gone")).unwrap();
    assert_ne!(go(&j, &b.command).code, 0);
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn zip_keeps_the_newest_and_cargo_only_cleans_idle_targets() {
    if !isolated("zip_keeps_the_newest_and_cargo_only_cleans_idle_targets") { return; }
    let (j, data, _, _, log) = setup("rczip");
    let h = j.home.clone();
    touch(&h.join("Documents/a"));
    let own = format!("Documents-{}", &crate::sources::uninstall::short_hash(&h.join("Documents").to_string_lossy())[..6]);
    for d in ["2025-01-01", "2025-01-02", "2025-01-03"] { touch(&h.join(format!("Backups/{own}-{d}.tar.gz"))); }
    // another folder of the same name saved here, and a file of theirs
    for f in ["Documents-000000-2025-01-01.tar.gz", "Documents-notes.tar.gz"] { touch(&h.join("Backups").join(f)); }
    let o = go(&j, &j.recipe("zip", &json!({ "from": "~/Documents", "to": "~/Backups", "keep": 2 }), false).unwrap().command);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let mut left: Vec<_> = std::fs::read_dir(h.join("Backups")).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
    left.sort();
    let today = left.iter().filter(|f| f.starts_with(&own) && !f.contains("2025-01")).count();
    // a failed run leaves no half archive
    let z = j.recipe("zip", &json!({ "from": "~/Documents", "to": "~/Backups", "keep": 2 }), false).unwrap().command.replace("'./Documents'", "'./nope'");
    assert!(go(&j, &z).code != 0 && std::fs::read_dir(h.join("Backups")).unwrap().count() == left.len());
    assert!(left.len() == 4 && today == 1 && [format!("{own}-2025-01-03.tar.gz").as_str(), "Documents-000000-2025-01-01.tar.gz", "Documents-notes.tar.gz"].iter().all(|f| left.iter().any(|l| l == f)), "{left:?}");

    for f in ["idle/Cargo.toml", "idle/target/CACHEDIR.TAG", "idle/target/debug/build/x/out/deep", "notours/Cargo.toml", "notours/target/x"] { touch(&h.join("Projects").join(f)); }
    let c = j.recipe("cargo", &json!({ "dir": "~/Projects", "days": 30 }), false).unwrap().command;
    let _ = std::fs::remove_file(&log);
    assert_eq!(go(&j, &c).code, 0);
    assert!(!log.exists(), "built today: left alone");
    assert_eq!(go(&j, &c.replace("-mtime -30", "-mtime +30")).code, 0);
    let p = h.join("Projects/idle");
    assert_eq!(std::fs::read_to_string(&log).unwrap().trim(), format!("cargo clean|--manifest-path|{0}/Cargo.toml|--target-dir|{0}/target|", p.display()));
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn a_recipe_job_is_remembered_changed_and_forgotten() {
    if !isolated("a_recipe_job_is_remembered_changed_and_forgotten") { return; }
    let (j, data, _, cron, _) = setup("rcmade");
    let body = |s: &str, days: u64| json!({ "scheduler": s, "label": "dev.hunt.clean-downloads", "schedule": if s == "cron" { json!("0 10 * * 0") } else { json!({ "StartCalendarInterval": { "Hour": 10, "Minute": 0 } }) },
        "command": "touch /tmp/ignored", "recipe": { "id": "folder", "params": { "dir": "~/Downloads", "days": days } } });
    j.create(&data, &body("launchd", 30)).unwrap();
    let path = j.home.join("Library/LaunchAgents/dev.hunt.clean-downloads.plist");
    let d: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(d["ProgramArguments"][2].as_str().unwrap().contains("-ctime +30"), "the server's command, never the page's");
    assert!(d["EnvironmentVariables"]["PATH"].as_str().unwrap().contains("/opt/homebrew/bin"));
    assert_eq!(d["StandardErrorPath"], json!(j.home.join("Library/Logs/Hunt/dev.hunt.clean-downloads.log")));
    let row = |d: &Value| { let mut r = vec![launchd_job(d, &path.to_string_lossy(), "user", &HashMap::new())]; Jobs::mark_recipes(&data, &mut r); r.remove(0) };
    assert_eq!((row(&d)["recipe"]["id"].clone(), row(&d)["recipe"]["params"]["days"].clone(), row(&d)["recipe"]["edited"].clone()), (json!("folder"), json!(30), json!(false)));
    let mut hand = d.clone();
    hand["ProgramArguments"][2] = json!("echo mine");
    assert_eq!(row(&hand)["recipe"]["edited"], true);
    // someone else's plist with the same name in another folder isn't it
    let mut other = vec![launchd_job(&d, "/Library/LaunchAgents/dev.hunt.clean-downloads.plist", "system-agent", &HashMap::new())];
    Jobs::mark_recipes(&data, &mut other);
    assert!(other[0]["recipe"].is_null());

    let mut swapped = vec![row(&d)];
    swapped[0]["hasProgram"] = json!(true);
    Jobs::mark_recipes(&data, &mut swapped);
    assert_eq!(swapped[0]["recipe"]["edited"], true, "Program runs instead of the recipe's command");

    // save: the same recipe with other parameters. The runner's plutil answers with the plist as it is
    let now = d.to_string();
    let inner = j.runner;
    let j = Jobs { runner: Box::new(move |f, a, i| if f == PLUTIL && a[1] == "json" { Out { code: 0, stdout: now.clone(), stderr: String::new() } } else { inner(f, a, i) }), ..j };
    *j.last.lock().unwrap() = vec![row(&d)];
    let id = row(&d)["id"].clone();
    j.save(&data, &json!({ "id": id, "recipe": { "id": "folder", "params": { "dir": "~/Downloads", "days": 90 } }, "schedule": null })).unwrap();
    let d: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(d["ProgramArguments"][2].as_str().unwrap().contains("-ctime +90") && d["StartCalendarInterval"]["Hour"] == 10 && d["EnvironmentVariables"]["PATH"].is_string());
    assert_eq!((row(&d)["recipe"]["params"]["days"].clone(), row(&d)["recipe"]["edited"].clone()), (json!(90), json!(false)));
    // the row was read before someone changed the command by hand: their version stays
    let mut stale = row(&d);
    stale["recipe"]["command"] = json!("what it was");
    *j.last.lock().unwrap() = vec![stale];
    let e = j.save(&data, &json!({ "id": id, "recipe": { "id": "folder", "params": { "dir": "~/Downloads", "days": 5 } } })).unwrap_err();
    assert!(e.msg.contains("changed outside"), "{e}");
    *j.last.lock().unwrap() = vec![row(&d)];
    assert!(j.save(&data, &json!({ "id": id, "recipe": { "id": "pnpm", "params": {} } })).is_err(), "not that job's recipe");
    j.delete(&data, &json!({ "id": id })).unwrap();
    assert!(!path.exists() && Jobs::recipes_made(&data).is_empty());

    // cron: the same line comes back as a row that knows its recipe, on or off, and a save rewrites it
    let short = json!({ "scheduler": "cron", "label": "dev.hunt.awake", "schedule": "0 9 * * 1-5", "recipe": { "id": "awake", "params": { "hours": 8, "what": "system" } } });
    j.create(&data, &short).unwrap();
    let rows = |t: &str| { let mut r = parse_crontab(t); Jobs::mark_recipes(&data, &mut r); r };
    let r = rows(&cron.lock().unwrap());
    assert_eq!((r[0]["recipe"]["id"].clone(), r[0]["recipe"]["label"].clone()), (json!("awake"), json!("dev.hunt.awake")));
    assert!(r[0]["program"].as_str().unwrap().contains("-t 28800"));
    *j.last.lock().unwrap() = r.clone();
    j.toggle(&data, &json!({ "id": r[0]["id"], "enable": false })).unwrap();
    let r = rows(&cron.lock().unwrap());
    assert!(r[0]["recipe"]["id"] == "awake" && r[0]["loaded"] == false);
    *j.last.lock().unwrap() = r.clone();
    j.save(&data, &json!({ "id": r[0]["id"], "schedule": "0 8 * * *", "recipe": { "id": "awake", "params": { "hours": 1, "what": "screen" } } })).unwrap();
    let r = rows(&cron.lock().unwrap());
    assert!(r.len() == 1 && r[0]["schedule"]["cron"] == "0 8 * * *" && r[0]["loaded"] == false && r[0]["program"].as_str().unwrap().contains("-id -t 3600"), "{r:?}");
    assert_eq!(r[0]["recipe"]["params"]["hours"], 1);
    *j.last.lock().unwrap() = r.clone();
    j.bulk(&data, &json!({ "op": "delete", "ids": [r[0]["id"]] })).unwrap();
    assert!(Jobs::recipes_made(&data).is_empty() && !cron.lock().unwrap().contains("caffeinate"));
    // a list that can't be read is said so, never replaced
    std::fs::write(data.join("job-recipes.json"), "[{ cut").unwrap();
    let r = j.create(&data, &short).unwrap();
    assert!(r["message"].as_str().is_some_and(|m| m.contains("couldn't note")) && cron.lock().unwrap().contains("caffeinate"), "{r}");
    assert_eq!(std::fs::read_to_string(data.join("job-recipes.json")).unwrap(), "[{ cut");
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}

#[test]
fn nvm_and_the_tools_folder_end_up_on_the_path() {
    if !isolated("nvm_and_the_tools_folder_end_up_on_the_path") { return; }
    let (j, data, _, _, _) = setup("rcnvm");
    for v in ["v9.1.0", "v22.3.0", "v20.10.0"] { touch(&j.home.join(format!(".nvm/versions/node/{v}/bin/npm"))); }
    let npm = nvm_tool(&j.home, "npm").unwrap();
    assert!(npm.ends_with("/v22.3.0/bin/npm"), "{npm}");
    assert!(job_path(&npm).starts_with(npm.strip_suffix("/npm").unwrap()));
    assert_eq!(job_path(""), "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin");
    std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
}
