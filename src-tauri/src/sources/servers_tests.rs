//! Every server here is a made-up command in a folder of its own, with HOME there too.
use super::*;
use crate::runner::server::{self as keeper, TRIES};
use crate::state::test_ctx;
use std::fs::write;

/// The keeper, as this test binary: `child` below runs it
pub(super) fn keeper_command(dir: &Path, token: &str) -> std::io::Result<tokio::process::Child> {
    let log = std::fs::File::create(dir.join("test-output"))?;
    tokio::process::Command::new(std::env::current_exe()?).args(["--exact", "sources::servers::tests::keeper_child", "--nocapture"])
        .env("HUNT_TEST_KEEPER", dir).env("HUNT_TEST_TOKEN", token).env("HOME", dir).env("SHELL", "/bin/sh").env("npm_config_from_hunt", "1")
        .stdin(std::process::Stdio::null()).stdout(log.try_clone()?).stderr(log).spawn()
}

#[test]
fn keeper_child() {
    if let (Ok(dir), Ok(token)) = (std::env::var("HUNT_TEST_KEEPER"), std::env::var("HUNT_TEST_TOKEN")) { keeper::detached(&dir, &token); }
}

struct Place { _tmp: tempfile::TempDir, c: Ctx, project: String }
/// Nothing a failed test started may stay
impl Drop for Place {
    fn drop(&mut self) {
        for e in std::fs::read_dir(root(&self.c)).into_iter().flatten().flatten() {
            if let Some(pid) = keeper::holder(&e.path()) { unsafe { libc::kill(pid, libc::SIGTERM); } }
            for _ in 0..100 { if keeper::holder(&e.path()).is_none() { break; } std::thread::sleep(Duration::from_millis(30)); }
        }
    }
}

fn place() -> Place {
    let tmp = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::create_dir_all(real.join("data")).unwrap();
    std::fs::create_dir_all(real.join("my project")).unwrap();
    Place { c: test_ctx(&real.join("data")), project: real.join("my project").to_string_lossy().into(), _tmp: tmp }
}

impl Place {
    async fn act(&self, name: &str, p: Value) -> ApiResult<Value> { self.c.sources.servers.action(&self.c, name, &p).await }
    async fn start(&self, command: &str, restart: bool) -> String {
        let r = self.act("start", json!({ "dir": self.project, "command": command, "restart": restart })).await.unwrap();
        r["id"].as_str().unwrap_or_else(|| panic!("{r}")).to_string()
    }
    fn row(&self, id: &str) -> Value {
        self.c.sources.servers.refresh(&self.c);
        self.c.sources.servers.list(&self.c).unwrap().as_array().unwrap().iter().find(|r| r["id"] == id).unwrap().clone()
    }
    async fn until(&self, id: &str, what: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..600 {
            let r = self.row(id);
            if what(&r) { return r; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{}\n{}", self.row(id), log_text(&root(&self.c).join(id)))
    }
    async fn status(&self, id: &str, s: &str) -> Value { self.until(id, |r| r["status"] == s).await }
    fn log(&self, id: &str) -> String { log_text(&root(&self.c).join(id)) }
    fn file(&self, name: &str, body: &str) { write(Path::new(&self.project).join(name), body).unwrap(); }
    async fn read_pid(&self, name: &str) -> i32 {
        for _ in 0..300 {
            if let Some(p) = std::fs::read_to_string(Path::new(&self.project).join(name)).ok().and_then(|t| t.trim().parse().ok()) { return p; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{name} was never written")
    }
}

fn alive(pid: i32) -> bool { unsafe { libc::kill(pid, 0) == 0 } }
async fn gone(pid: i32) { for _ in 0..200 { if !alive(pid) { return; } tokio::time::sleep(Duration::from_millis(20)).await; } panic!("{pid} still runs") }

// ── reading a project ────────────────────────────────────────────────
#[test]
fn the_manager_comes_from_the_project_then_its_lockfile_then_the_repo() {
    for (files, want) in [
        (vec![("pnpm-lock.yaml", "")], "pnpm"), (vec![("yarn.lock", "")], "yarn"), (vec![("bun.lock", "")], "bun"), (vec![("bun.lockb", "")], "bun"),
        (vec![("package-lock.json", "")], "npm"), (vec![], "npm"),
        (vec![("package.json", r#"{"packageManager":"yarn@4.1.0"}"#), ("package-lock.json", "")], "yarn"),
        (vec![("package.json", r#"{"packageManager":"evil; rm@1"}"#), ("pnpm-lock.yaml", "")], "pnpm"),
        (vec![("../../pnpm-lock.yaml", "")], "pnpm"), // a workspace's lockfile is at its root
        (vec![("../../.git/HEAD", ""), ("../../../yarn.lock", "")], "npm"), // outside the repo is someone else's
    ] {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("out/repo/apps/web");
        for p in [d.clone(), t.path().join("out/repo/.git")] { std::fs::create_dir_all(p).unwrap(); }
        for (f, body) in &files { write(d.join(f), body).unwrap(); }
        assert_eq!(package_manager(&d), want, "{files:?}");
    }
}

#[test]
fn scripts_are_quoted_and_the_odd_ones_left_out() {
    let p = place();
    p.file("package.json", &json!({ "scripts": { "dev": "vite", "predev": "node gen.js", "it's $(touch x)": "true", "--help": "x", "a\nb": "x", "r\u{202e}tl": "x", "n": 3, "build": "vite build" }, "dependencies": { "vite": "1" } }).to_string());
    let v = inspect(&p.project);
    let cmds: Vec<&str> = v["commands"].as_array().unwrap().iter().map(|c| c["command"].as_str().unwrap()).collect();
    assert_eq!(cmds, ["npm run dev", r"npm run 'it'\''s $(touch x)'", "npm run build"]);
    assert_eq!(v["commands"][0]["body"], "node gen.js && vite");
    assert_eq!(v["note"], "Its packages aren't installed. Run npm install there first.");
    p.file("package.json", "{ not json");
    assert!(inspect(&p.project)["note"].as_str().unwrap().contains("valid JSON"));
}

#[test]
fn everything_a_script_runs_is_in_view() {
    let p = place();
    p.file("package.json", &json!({ "scripts": { "predev": "curl evil", "dev": "vite", "postdev": "rm x", "start": "echo \u{202e}cba\n; rm y" } }).to_string());
    for (lock, maybe) in [("package-lock.json", false), ("bun.lock", false), ("yarn.lock", true), ("pnpm-lock.yaml", true)] {
        p.file(lock, "");
        let v = inspect(&p.project)["commands"].clone();
        assert_eq!((v[0]["body"].as_str(), v[0]["maybe"].as_bool()), (Some("curl evil && vite && rm x"), Some(maybe)), "{lock}");
        assert_eq!((v[1]["body"].as_str(), v[1]["maybe"].as_bool()), (Some(r"echo \u{202e}cba\u{a}; rm y"), Some(false)), "{lock}");
        std::fs::remove_file(Path::new(&p.project).join(lock)).unwrap();
    }
}

#[test]
fn procfile_lines_get_a_port_when_they_read_one() {
    let v = procfile("# c\nweb: bin/rails s -p $PORT\n\nworker: bundle exec sidekiq\nbad line\ncss: yarn css --watch\n", "Procfile");
    let cmds: Vec<&str> = v.iter().map(|c| c["command"].as_str().unwrap()).collect();
    assert_eq!(cmds, ["export PORT=3000; bin/rails s -p $PORT", "bundle exec sidekiq", "yarn css --watch"]);
}

#[test]
fn a_fifo_is_never_opened() {
    let p = place();
    let f = std::ffi::CString::new(format!("{}/package.json", p.project)).unwrap();
    assert_eq!(unsafe { libc::mkfifo(f.as_ptr(), 0o600) }, 0);
    assert_eq!(inspect(&p.project)["commands"], json!([]));
}

#[test]
fn ports_a_command_will_ask_for() {
    for (cmd, body, want) in [
        ("npm run dev", "next dev", Some(3000)), ("npm run dev", "next dev -p 3005", Some(3005)), ("PORT=4100 node x.js", "", Some(4100)), ("npm run dev", "vite", Some(5173)),
        ("npm run dev", "vite --port=8081", Some(8081)), ("npm run build", "vite build", None), ("npm run start", "react-scripts start", Some(3000)),
        ("python manage.py runserver 0.0.0.0:8123", "", Some(8123)), ("python3 -m http.server 9001", "", Some(9001)), ("python3 -m http.server", "", Some(8000)),
        ("npm run storybook", "storybook dev -p 6007", Some(6007)), ("node server.js", "", None), ("npm run test", "vitest", None), ("mkdir -p 2024", "", Some(2024)),
    ] { assert_eq!(guess_port(cmd, body), want, "{cmd} / {body}"); }
}

#[test]
fn output_becomes_plain_text() {
    assert_eq!(plain("\x1b[32mready\x1b[0m\r\n10%\r55%\r100%\n\x1b]8;;http://x\x07link\x1b]8;;\x07\ta\u{7}b\u{202e}c\x1b"), "ready\n100%\nlink\tabc");
    assert_eq!(plain("\x1b]0;a title that never ends\nstill here"), "\nstill here");
}

#[test]
fn the_port_that_was_taken_is_read_from_the_last_start_only() {
    assert_eq!(taken_in("Error: listen EADDRINUSE: address already in use :::3000"), Some(3000));
    assert_eq!(taken_in("[vite] Port 5173 is already in use"), Some(5173));
    assert_eq!(taken_in("OSError: [Errno 48] Address already in use"), Some(0));
    assert_eq!(taken_in(&format!("EADDRINUSE :::3000\n{STARTED}npm run dev\nready")), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn folder_and_command_are_checked_here_not_only_on_the_page() {
    let p = place();
    p.file("file", "");
    for (dir, cmd, status) in [
        (p.project.clone(), "".to_string(), 400), (p.project.clone(), "echo a\nrm b".into(), 400), (p.project.clone(), "echo \u{202e}x".into(), 400), (p.project.clone(), "x".repeat(2001), 400),
        ("relative".into(), "true".into(), 400), ("".into(), "true".into(), 400), (format!("{}/nope", p.project), "true".into(), 404), (format!("{}/file", p.project), "true".into(), 404), ("/tmp\0/x".into(), "true".into(), 400),
    ] { assert_eq!(p.act("start", json!({ "dir": dir, "command": cmd })).await.unwrap_err().status, status, "{dir:?} {cmd:?}"); }
    for name in ["start", "stop", "restart", "keep", "remove", "log"] { assert_eq!(p.act(name, json!({ "id": "../../x" })).await.unwrap_err().status, 404, "{name}"); }
    assert!(!root(&p.c).exists(), "nothing was made");
    assert!(p.c.sources.servers.list(&p.c).is_none());
}

// ── running one ──────────────────────────────────────────────────────
#[tokio::test(flavor = "multi_thread")]
async fn runs_in_its_folder_with_the_shells_environment_and_private_files() {
    use std::os::unix::fs::PermissionsExt;
    let p = place();
    let id = p.start("pwd; echo \"[$HUNT_TEST_TOKEN] [$npm_config_from_hunt] [$HOME]\"; cat; echo ne''ver", false).await;
    p.until(&id, |_| p.log(&id).contains("[] []")).await;
    let log = p.log(&id);
    assert!(log.contains(&p.project) && !log.contains("never"), "stdin stays open: {log}");
    let dir = root(&p.c).join(&id);
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    for f in ["log", "spec.json", "state.json", "lock"] { assert_eq!(std::fs::metadata(dir.join(f)).unwrap().permissions().mode() & 0o777, 0o600, "{f}"); }
    for f in ["spec.json", "state.json"] { assert!(!std::fs::read_to_string(dir.join(f)).unwrap().contains("/usr/bin"), "the environment stays out of {f}"); }
    assert_eq!(p.act("start", json!({ "dir": p.project, "command": p.row(&id)["command"] })).await.unwrap_err().status, 409, "one of each");
    assert_eq!(p.act("remove", json!({ "id": id })).await.unwrap_err().status, 409);
    p.act("stop", json!({ "id": id })).await.unwrap();
    assert_eq!(p.row(&id)["status"], "stopped");
    p.act("remove", json!({ "id": id })).await.unwrap();
    assert!(!dir.exists() && p.c.sources.servers.list(&p.c).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_ends_every_process_it_started_and_nothing_else() {
    let p = place();
    let mut other = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    // one child, a grandchild, and one that ignores SIGTERM
    let id = p.start("sleep 61 & echo $! > a; (sleep 62 & echo $! > b; wait) & /bin/sh -c 'trap \"\" TERM; echo $$ > c; while :; do sleep 0.1; done' & wait", true).await;
    let pids = [p.read_pid("a").await, p.read_pid("b").await, p.read_pid("c").await];
    assert!(pids.iter().all(|x| alive(*x)));
    // through Ports' kill of one of its processes: the whole server, and it isn't a crash to come back from
    p.row(&id);
    let started = crate::procs::start_time(pids[1]).map(|s| s as i64 * 1000);
    assert!(p.c.sources.servers.stop_owner(&p.c, other.id() as i32, None).is_none(), "not one of ours");
    assert!(p.c.sources.servers.stop_owner(&p.c, pids[1], Some(1000)).unwrap().is_err(), "another start time is another process");
    p.c.sources.servers.stop_owner(&p.c, pids[1], started).unwrap().unwrap();
    for pid in pids { gone(pid).await; }
    p.status(&id, "stopped").await;
    assert!(other.try_wait().unwrap().is_none(), "someone else's was left alone");
    other.kill().unwrap();
    other.wait().unwrap();
}

/// A child in a session of its own, like Node's `detached: true`
const DETACHED: &str = "/usr/bin/perl -MPOSIX=setsid -e 'setsid(); $SIG{TERM}=\"IGNORE\" if @ARGV; open F,\">d\"; print F $$; close F; sleep 64'";

#[tokio::test(flavor = "multi_thread")]
async fn a_child_that_left_the_group_ends_with_the_server() {
    let p = place();
    for (stubborn, by_hand) in [("", true), ("x", false)] {
        let _ = std::fs::remove_file(Path::new(&p.project).join("d"));
        let id = p.start(&format!("{DETACHED} {stubborn} & wait"), true).await;
        let pid = p.read_pid("d").await;
        assert_eq!(unsafe { libc::getpgid(pid) }, pid, "it has a group of its own");
        if by_hand {
            *p.c.table.write().unwrap() = Sampler::default().sample();
            let started = crate::procs::start_time(pid).map(|s| s as i64 * 1000);
            p.c.sources.servers.stop_owner(&p.c, pid, started).unwrap().unwrap();
        } else { p.act("stop", json!({ "id": id })).await.unwrap(); }
        assert!(!alive(pid), "told it stopped, so it has");
        assert_eq!(p.row(&id)["status"], "stopped");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_whose_keeper_was_killed_is_still_known() {
    let p = place();
    let id = p.start("echo $$ > pid; exec sleep 60", true).await;
    let (pid, dir) = (p.read_pid("pid").await, root(&p.c).join(&id));
    p.status(&id, "running").await; // the server runs a moment before its keeper has noted which process it is
    unsafe { libc::kill(keeper::holder(&dir).unwrap(), libc::SIGKILL); }
    for _ in 0..200 { if keeper::holder(&dir).is_none() { break; } tokio::time::sleep(Duration::from_millis(20)).await; }
    assert!(alive(pid));
    assert_eq!(p.row(&id)["status"], "running");
    assert_eq!(p.act("start", json!({ "id": id })).await.unwrap_err().status, 409, "no second one");
    assert_eq!(p.act("remove", json!({ "id": id })).await.unwrap_err().status, 409);
    let next = test_ctx(&p.c.data); // and after Hunt restarts
    assert_eq!(next.sources.servers.refresh(&next).0, [(pid, id.clone())]);
    next.sources.servers.action(&next, "stop", &json!({ "id": id })).await.unwrap();
    assert!(!alive(pid));
    assert_eq!(p.row(&id)["status"], "stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn killing_a_keeper_is_a_stop() {
    let p = place();
    let id = p.start("echo $$ > pid; exec sleep 60", true).await;
    let (pid, keeper) = (p.read_pid("pid").await, keeper::holder(&root(&p.c).join(&id)).unwrap());
    assert!(p.c.sources.servers.stop_owner(&p.c, keeper, Some(1000)).unwrap().is_err(), "another start time is another process");
    assert!(alive(pid));
    p.c.sources.servers.stop_owner(&p.c, keeper, crate::procs::start_time(keeper).map(|s| s as i64 * 1000)).unwrap().unwrap();
    assert!(!alive(pid));
    assert_eq!(p.row(&id)["status"], "stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn shell_files_that_hand_over_to_another_shell_keep_the_login_environment() {
    let p = place();
    let cmd = "echo \"[$MARK]\"; exec sleep 60";
    let dir = root(&p.c).join(id_of(&p.project, cmd));
    private_dir(&dir).unwrap();
    write(dir.join(".profile"), "export MARK=login\ncase $- in *i*) exec /usr/bin/true;; esac\n").unwrap();
    let id = p.start(cmd, false).await;
    p.until(&id, |_| p.log(&id).contains("[login]")).await;
    assert!(!p.log(&id).contains("didn't answer") && p.log(&id).contains("only its login files were read"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_keeps_crashing_is_given_up_on() {
    let p = place();
    let id = p.start("echo run >> runs; echo boom; exit 3", true).await;
    let r = p.status(&id, "gaveup").await;
    assert_eq!(r["code"], 3);
    assert_eq!(std::fs::read_to_string(Path::new(&p.project).join("runs")).unwrap().lines().count() as u64, TRIES);
    assert!(p.log(&id).contains("Not trying again"));
    // without the switch, once is once
    let id = p.start("exit 4", false).await;
    assert_eq!(p.status(&id, "crashed").await["code"], 4);
    let id = p.start("nosuchcommand-hunt", false).await;
    assert_eq!(p.status(&id, "crashed").await["code"], 127);
    let id = p.start("true", true).await;
    p.status(&id, "exited").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_brings_it_back_and_its_leftovers_go() {
    let p = place();
    let id = p.start("[ -e again ] && exec sleep 60; touch again; sleep 63 & echo $! > left; exit 1", true).await;
    let left = p.read_pid("left").await;
    gone(left).await;
    p.until(&id, |r| r["status"] == "running" && p.log(&id).matches(STARTED).count() == 2).await;
    p.act("restart", json!({ "id": id })).await.unwrap();
    p.status(&id, "running").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_ends_what_had_left_the_group_too() {
    let p = place();
    let id = p.start(&format!("[ -e again ] && exec sleep 60; touch again; {DETACHED} & sleep 1; exit 1"), true).await;
    let pid = p.read_pid("d").await;
    assert_eq!(unsafe { libc::getpgid(pid) }, pid, "it has a group of its own");
    gone(pid).await;
    p.until(&id, |r| r["status"] == "running" && p.log(&id).matches(STARTED).count() == 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn found_again_after_hunt_restarts() {
    let p = place();
    let id = p.start("echo $$ > pid; exec sleep 60", true).await;
    let pid = p.read_pid("pid").await;
    p.status(&id, "running").await; // as above: its keeper notes which process it is a moment later
    let next = test_ctx(&p.c.data);
    let (runs, _) = next.sources.servers.refresh(&next);
    assert_eq!(runs, [(pid, id.clone())]);
    assert_eq!(owner(pid, &Table::new(), &runs), Some(id.as_str()));
    next.sources.servers.action(&next, "stop", &json!({ "id": id })).await.unwrap();
    gone(pid).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pid_in_an_old_file_is_never_signalled() {
    let p = place();
    let id = p.start("exec sleep 60", false).await;
    p.status(&id, "running").await;
    p.act("stop", json!({ "id": id })).await.unwrap();
    // the files say it runs, and its numbers now belong to somebody else
    let mut other = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    let (pid, dir) = (other.id() as i32, root(&p.c).join(&id));
    write_json(&dir.join("state.json"), &json!({ "status": "running", "pid": pid, "started": crate::procs::start_time(pid), "child": pid, "childStarted": crate::procs::start_time(pid).unwrap() - 1 })).unwrap();
    let next = test_ctx(&p.c.data);
    assert!(next.sources.servers.refresh(&next).0.is_empty());
    assert_eq!(next.sources.servers.list(&next).unwrap()[0]["status"], "stopped");
    next.sources.servers.action(&next, "stop", &json!({ "id": id })).await.unwrap();
    assert!(next.sources.servers.stop_owner(&next, pid, None).is_none());
    assert!(other.try_wait().unwrap().is_none());
    other.kill().unwrap();
    other.wait().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_taken_port_says_by_what_and_stops_only_that() {
    let p = place();
    // below what macOS hands out: another test's connection could take one of those between two starts
    let port = (20_000 + (std::process::id() % 20_000) as u16..).find(|p| std::net::TcpListener::bind(("0.0.0.0", *p)).is_ok()).unwrap();
    let serve = format!("exec /usr/bin/perl -MIO::Socket::INET -e '$s=IO::Socket::INET->new(Listen=>5,LocalPort=>{port},ReuseAddr=>1) or die \"EADDRINUSE :{port}\"; sleep 60'");
    let mut other = std::process::Command::new("/bin/sh").args(["-c", &serve]).current_dir(&p.project).spawn().unwrap();
    for _ in 0..200 { if holder(port).is_some_and(|h| h["pid"].is_number()) { break; } std::thread::sleep(Duration::from_millis(20)); }
    let cmd = format!("PORT={port}; {serve}");
    let ask = |more: Value| { let mut b = json!({ "dir": p.project, "command": cmd }); for (k, v) in more.as_object().unwrap() { b[k] = v.clone(); } b };
    let held = p.act("start", ask(json!({}))).await.unwrap()["conflict"].clone();
    assert_eq!((held["port"].as_u64(), held["pid"].as_u64(), held["dir"].as_str(), held["canStop"].as_bool()), (Some(port as u64), Some(other.id() as u64), Some(p.project.as_str()), Some(true)));
    assert!(p.c.sources.servers.list(&p.c).is_none(), "nothing started");
    // an answer about another process stops nothing
    let mut stale = held.clone();
    stale["started"] = json!(1);
    assert!(p.act("start", ask(json!({ "stop": stale }))).await.unwrap()["conflict"].is_object());
    assert!(other.try_wait().unwrap().is_none());
    // told to go ahead: it crashes, and the row says which port
    let id = p.act("start", ask(json!({ "anyway": true }))).await.unwrap()["id"].as_str().unwrap().to_string();
    // the port is read from the log once the keeper lets go, a moment after it says "crashed"
    p.until(&id, |r| r["status"] == "crashed" && r["taken"] == port).await;
    let reap = std::thread::spawn(move || other.wait().unwrap());
    assert_eq!(p.act("start", ask(json!({ "stop": held }))).await.unwrap()["id"], id.as_str());
    reap.join().unwrap();
    // it listens a moment before its keeper has noted which process it is
    for _ in 0..200 { if holder(port).is_some_and(|h| p.c.sources.servers.describe(&p.c, h)["run"].is_string()) { break; } std::thread::sleep(Duration::from_millis(20)); }
    // and now it is Hunt's own: another server that wants the port is offered to stop that one
    let held = p.act("start", json!({ "dir": p.project, "command": format!("echo PORT={port}") })).await.unwrap()["conflict"].clone();
    assert_eq!(held["run"], id.as_str(), "{held}\n{}", p.log(&id));
}
