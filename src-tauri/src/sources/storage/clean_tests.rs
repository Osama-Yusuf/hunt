//! Fixture-based tests for storage cleanup and accounting.
use super::cleanup::{LOG, docker_reclaimed, freed_log, run_thinning};
use super::findings::{How, Item, findings, settle};
use super::hidden::Snapshots;
use super::map::{MAP, rescan_marks, save_rescan_mark};
use super::remove::{
    STAGING_ATTR, delete, delete_with, remove_staged, rename_exclusive_with, stage_delete,
    stage_delete_with,
};
use super::state::Storage;
use super::tool;
use crate::state::Ctx;
use crate::util::{find_bin, home, now_ms};
use crate::walk::{self, Progress, Tree};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::time::{sleep, timeout};

// home() and the application context are process-wide. Give each case a fresh
// process with only fixture binaries on PATH, without changing other tests' env.
pub(super) fn in_fixture(test: &str) -> Option<&'static Ctx> {
    if crate::migration::var("HUNT_CLEAN_TEST").as_deref() == Ok(test) {
        let root = PathBuf::from(crate::migration::var_os("HUNT_STORAGE_ROOT").unwrap());
        assert_eq!(home(), root.join("home"));
        return Some(crate::state::init(
            root.clone(),
            root.join("data"),
            root.join("data/settings.json"),
            false,
        ));
    }
    let fixture = std::env::temp_dir().join(format!(
        "hunt-clean-{}-{}-{}",
        test.rsplit("::").next().unwrap(),
        std::process::id(),
        now_ms()
    ));
    let root = fixture.join("root");
    for dir in ["home", "bin", "data", "tmp"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let root = root.canonicalize().unwrap();
    fs::create_dir(fixture.join("outside")).unwrap();
    fs::write(fixture.join("outside/keep"), "untouched").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &if test.contains("::") { format!("sources::storage::{test}") } else { format!("sources::storage::clean_tests::{test}") },
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", root.join("home"))
        .env("PATH", root.join("bin"))
        .env("TMPDIR", root.join("tmp"))
        .env("HUNT_STORAGE_ROOT", &root)
        .env("HUNT_CLEAN_TEST", test)
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(
        fs::read(fixture.join("outside/keep")).unwrap(),
        b"untouched"
    );
    fs::remove_dir_all(fixture).unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    None
}

fn tool(c: &Ctx, name: &str, script: &str) -> PathBuf {
    let root = home().parent().unwrap().to_owned();
    let bin = root.join("bin").join(name);
    fs::write(&bin, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    // find_bin also searches GUI install locations. Never run anything from one of them.
    assert_eq!(
        find_bin(name).as_deref().map(Path::new),
        Some(bin.as_path())
    );
    c.sources.storage.st.lock().unwrap().items.push(Item {
        id: name.into(),
        group: "caches",
        title: name.into(),
        path: None,
        size: 1234,
        shared: 0,
        how: How::Command(vec![name.into()]),
        after: String::new(),
        pick: true,
        age: None,
        blocked: None,
    });
    bin
}

fn entries(c: &Ctx) -> Vec<Value> {
    fs::read_to_string(c.data.join(LOG))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[tokio::test]
async fn restored_map_and_clean_list_publish_before_snapshots() {
    let Some(c) = in_fixture("restored_map_and_clean_list_publish_before_snapshots") else { return };
    tool(c, "fixture-cache", "exit 0");
    let items = c.sources.storage.st.lock().unwrap().items.clone();
    let tree = Arc::new(walk::walk(home().to_str().unwrap(), &[], &Progress::default()));
    let poke = &c.sources.pokes[crate::sources::idx("storage").unwrap()];
    for replaced in [false, true] {
        let storage = Storage::default();
        let lock = storage.snapshot_lock.lock().await;
        let read_done = tokio::sync::Notify::new();
        let mock = async {
            read_done.notified().await;
            let mut snaps = Snapshots::default();
            snaps.count = Some(3);
            snaps
        };
        let mut restore = std::pin::pin!(storage.publish_restore(c, tree.clone(), items.clone(), [100, 1, 9], mock));
        assert!(futures_util::poll!(&mut restore).is_pending());
        assert!(futures_util::poll!(std::pin::pin!(poke.notified())).is_ready());
        {
            let mut st = storage.st.lock().unwrap();
            assert!(Arc::ptr_eq(st.tree.as_ref().unwrap(), &tree));
            assert_eq!(st.items, items);
            assert_eq!(st.snapshots.count, None);
            if replaced {
                st.at = 200;
                st.snapshots.count = Some(5);
            }
        }
        drop(lock);
        if !replaced {
            assert!(futures_util::poll!(&mut restore).is_pending());
            assert_eq!(storage.st.lock().unwrap().snapshots.count, None);
        }
        read_done.notify_one();
        restore.await;
        assert_eq!(storage.st.lock().unwrap().snapshots.count, Some(if replaced { 5 } else { 3 }));
        assert_eq!(futures_util::poll!(std::pin::pin!(poke.notified())).is_ready(), !replaced);
    }
}

#[test]
fn scan_uses_saved_estimates_before_restore_publishes() {
    let Some(c) = in_fixture("scan_uses_saved_estimates_before_restore_publishes") else { return };
    let h = home();
    let dir = h.join("Documents");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("fixture"), vec![1; 8192]).unwrap();
    let path = dir.to_str().unwrap();
    let previous = walk::walk(h.to_str().unwrap(), &[], &Progress::default());
    let size = previous.size(path).unwrap();
    assert!(size > 0);
    previous.save(&c.data.join(MAP), [100, 1, 0]).unwrap();
    let storage = &c.sources.storage;
    {
        let mut st = storage.st.lock().unwrap();
        st.restored = true;
        st.running = true;
    }
    let tree = storage.walk(h.to_str().unwrap(), &[path.into()], &c.data);
    assert_eq!(tree.denied.unwrap(), [walk::Denied { path: path.into(), estimate: size }]);
    assert!(storage.st.lock().unwrap().tree.is_none());
}

#[tokio::test]
async fn stop_while_waiting_for_snapshots_keeps_previous_scan() {
    let Some(c) = in_fixture("stop_while_waiting_for_snapshots_keeps_previous_scan") else { return };
    let storage = &c.sources.storage;
    let tree = Arc::new(walk::walk(home().to_str().unwrap(), &[], &Progress::default()));
    {
        let mut st = storage.st.lock().unwrap();
        st.at = 123;
        st.tree = Some(tree.clone());
        st.running = true;
    }
    storage.week.store(true, Ordering::Relaxed);
    let _thinning = storage.snapshot_lock.lock().await;
    let mut finishing = std::pin::pin!(storage.finish_scan(Some(Arc::new((*tree).clone())), vec![]));
    assert!(futures_util::poll!(&mut finishing).is_pending());
    storage.action(c, "stop", &json!({})).await.unwrap();
    assert!(!timeout(Duration::from_secs(1), finishing).await.unwrap());
    let st = storage.st.lock().unwrap();
    assert!(!st.running && !storage.week.load(Ordering::Relaxed));
    assert_eq!(st.at, 123);
    assert!(Arc::ptr_eq(st.tree.as_ref().unwrap(), &tree));
}

#[tokio::test]
async fn thinning_history_credits_only_measured_recovery() {
    let Some(c) = in_fixture("thinning_history_credits_only_measured_recovery") else { return };
    for (before, after, code, expected) in [
        (Some(50), Some(70), 0, 20), (Some(70), Some(50), 0, 0),
        (None, Some(70), 0, 0), (Some(50), None, 0, 0), (Some(50), Some(70), 1, 0),
    ] {
        let ran = std::cell::Cell::new(false);
        let mock = async {
            ran.set(true);
            crate::util::Out { code, stdout: String::new(), stderr: String::new() }
        };
        let result = run_thinning(c, mock, || if ran.get() { after } else { before }).await;
        let entry = entries(c).pop().unwrap();
        assert_eq!(entry["do"], "thinSnapshots");
        if code == 0 {
            assert_eq!(result.unwrap()["freed"], expected);
            assert_eq!(entry["status"], "done");
            assert_eq!(entry["freed"], expected);
        } else {
            assert!(result.is_err());
            assert_eq!(entry["status"], "failed");
        }
    }
    let history = freed_log(c, 0);
    let credited: Vec<_> = history["log"].as_array().unwrap().iter().map(|v| v[1].as_u64().unwrap()).collect();
    assert_eq!(credited, [20, 0, 0, 0]);
}

#[tokio::test]
async fn clean_finishing_during_thinning_keeps_the_only_credit() {
    let Some(c) = in_fixture("clean_finishing_during_thinning_keeps_the_only_credit") else { return };
    let storage = &c.sources.storage;
    tool(c, "fixture-prune", "echo 'Total reclaimed space: 20B'");
    storage.st.lock().unwrap().items[0].id = "docker:images".into();
    let mock_tmutil = async {
        assert_eq!(storage.run(c, "docker:images", "mock").await.unwrap()["freed"], 20);
        crate::util::Out::default()
    };
    let mut samples = [50, 70].into_iter();
    let result = run_thinning(c, mock_tmutil, || samples.next()).await.unwrap();
    assert_eq!(result["freed"], 0);
    let entry = entries(c).pop().unwrap();
    assert_eq!(entry["do"], "thinSnapshots");
    assert_eq!(entry["status"], "done");
    assert_eq!(entry["unattributed"], true);
    assert_eq!(entry["freed"], 0);
    let history = freed_log(c, 0);
    let credits: Vec<_> = history["log"].as_array().unwrap().iter().map(|v| v[1].as_u64().unwrap()).collect();
    assert_eq!(credits, [20, 0]);
}

#[tokio::test]
async fn thinning_inside_clean_window_excludes_disk_delta() {
    let Some(c) = in_fixture("thinning_inside_clean_window_excludes_disk_delta") else { return };
    let storage = &c.sources.storage;
    for overlap in [true, false] {
        tool(c, "fixture-cache", r#"while [ ! -f "$HOME/resume" ]; do /bin/sleep 0.01; done"#);
        let mut samples = [100, 10_100].into_iter();
        let mut clean = std::pin::pin!(storage.clean_item(c, "fixture-cache", "cache", || samples.next()));
        if overlap {
            assert!(futures_util::poll!(&mut clean).is_pending());
            let mock_tmutil = async { crate::util::Out::default() };
            let thin = run_thinning(c, mock_tmutil, || Some(100)).await.unwrap();
            assert_eq!(thin["freed"], 0);
            fs::write(home().join("resume"), "").unwrap();
        }
        let expected = if overlap { 0 } else { 10_000 };
        assert_eq!(clean.await.unwrap()["freed"], expected);
        let entry = entries(c).pop().unwrap();
        assert_eq!(entry["unattributed"], overlap);
        assert_eq!(entry["freed"], expected);
        assert_eq!(freed_log(c, 0)["log"].as_array().unwrap().last().unwrap()[1], expected);
    }
}

#[tokio::test]
async fn stop_reaps_hanging_tool_and_its_child() {
    let Some(c) = in_fixture("stop_reaps_hanging_tool_and_its_child") else {
        return;
    };
    let storage = &c.sources.storage;
    tool(
        c,
        "fixture-hang",
        r#"
        /bin/sleep 86400 &
        echo "$$ $!" > "$HOME/processes"
        wait
    "#,
    );
    let task = tokio::spawn(async move {
        storage
            .action(c, "run", &json!({"id":"fixture-hang","step":"mine"}))
            .await
    });
    wait_for_file("processes").await;
    let pids: Vec<i32> = fs::read_to_string(home().join("processes"))
        .unwrap()
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    assert_eq!(
        storage
            .action(c, "stopClean", &json!({"step":"other"}))
            .await
            .unwrap()["active"],
        false
    );
    timeout(Duration::from_secs(2), async {
        assert_eq!(
            storage
                .action(c, "stopClean", &json!({"step":"mine"}))
                .await
                .unwrap()["active"],
            true
        );
        assert_eq!(task.await.unwrap().unwrap()["stopped"], true);
        for pid in pids {
            while unsafe { libc::kill(pid, 0) } == 0 {
                sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ESRCH)
            );
        }
    })
    .await
    .unwrap();
    assert_eq!(entries(c)[0]["status"], "stopped");
    assert!(freed_log(c, 0)["log"].as_array().unwrap().is_empty());
    assert!(
        storage
            .st
            .lock()
            .unwrap()
            .items
            .iter()
            .any(|i| i.id == "fixture-hang" && i.size == 0 && i.blocked.is_some())
    );
    assert!(!storage.tools.stop("mine"));
    assert!(!storage.prog.stop.load(Ordering::Relaxed));
}

#[tokio::test]
async fn failed_step_reports_reason_and_next_step_succeeds() {
    let Some(c) = in_fixture("failed_step_reports_reason_and_next_step_succeeds") else {
        return;
    };
    let storage = &c.sources.storage;
    tool(
        c,
        "fixture-prune",
        "echo 'store permission denied' >&2; exit 1",
    );
    tool(
        c,
        "fixture-next",
        r#"test "$CI" = 1 && ! read -r line && echo done > "$HOME/next""#,
    );
    let run = |id| async move {
        storage
            .action(c, "run", &json!({"id":id,"step":"mine"}))
            .await
    };
    let error = run("fixture-prune").await.unwrap_err().msg;
    assert!(
        error.contains("exit status: 1") && error.contains("store permission denied"),
        "{error}"
    );
    let success = run("fixture-next").await.unwrap();
    assert_eq!(fs::read_to_string(home().join("next")).unwrap(), "done\n");
    let log = entries(c);
    assert_eq!(log.len(), 2);
    assert_eq!(log[0]["status"], "failed");
    assert_eq!(log[0]["error"], error);
    assert_eq!(log[1]["do"], "fixture-next");
    assert_eq!(
        freed_log(c, 0)["log"],
        json!([[log[1]["t"], success["freed"]]])
    );
    let missing = tool(c, "fixture-removed", "exit 0");
    fs::remove_file(missing).unwrap();
    let error = run("fixture-removed").await.unwrap_err().msg;
    assert!(error.contains("fixture-removed") && error.contains("PATH"));
    assert_eq!(entries(c).last().unwrap()["error"], error);

    let outside = home().parent().unwrap().parent().unwrap().join("outside");
    let mut item = storage.st.lock().unwrap().items[0].clone();
    item.id = "outside".into();
    item.how = How::Delete;
    item.path = Some(outside.to_string_lossy().into_owned());
    storage.st.lock().unwrap().items.push(item);
    assert!(run("outside").await.is_err());
    assert_eq!(fs::read(outside.join("keep")).unwrap(), b"untouched");
}

#[tokio::test]
async fn uv_0_12_cache_in_use_fails_fast() {
    let Some(c) = in_fixture("uv_0_12_cache_in_use_fails_fast") else {
        return;
    };
    let tools = &c.sources.storage.tools;
    let bin = tool(
        c,
        "fixture-uv",
        r#"
        test "$UV_LOCK_TIMEOUT" = 0
        printf 'Cache is currently in-use, waiting for other uv ' >&2
        /bin/sleep 0.05
        printf 'processes to finish (use `--force` to override)' >&2
        exec /bin/sleep 86400
    "#,
    );
    let result = timeout(
        Duration::from_secs(2),
        tools.run(
            bin.to_str().unwrap(),
            &["uv".into()],
            "busy",
            tool::OVERALL_LIMIT,
        ),
    )
    .await
    .unwrap();
    assert!(
        result
            .unwrap_err()
            .msg
            .contains("Close the other uv process")
    );
}

#[tokio::test]
async fn timeout_allows_cleanup_and_uses_singular_second() {
    let Some(c) = in_fixture("timeout_allows_cleanup_and_uses_singular_second") else {
        return;
    };
    let tools = &c.sources.storage.tools;
    let bin = tool(
        c,
        "fixture-timeout",
        r#"
        trap 'echo finished > "$HOME/term"; exit 0' TERM
        /bin/sleep 86400 &
        wait
    "#,
    );
    // under load the 1s limit can hit sh before its trap is in place, or as it forks; that run proves nothing,
    // so rerun. Killing without TERM first would fail all five
    for _ in 0..5 {
        let outcome = tools
            .run(
                bin.to_str().unwrap(),
                &["fixture-timeout".into()],
                "slow",
                Duration::from_secs(1),
            )
            .await
            .unwrap();
        assert_eq!(
            outcome,
            tool::Outcome::TimedOut("fixture-timeout timed out after 1 second".into())
        );
        if fs::read_to_string(home().join("term")).is_ok_and(|t| t == "finished\n") { return; }
    }
    panic!("the tool never got to finish its cleanup in 5 runs");
}

async fn wait_for_file(name: &str) {
    timeout(Duration::from_secs(3), async {
        // `>` creates the file before echo writes; wait for the whole line
        while !fs::read_to_string(home().join(name)).is_ok_and(|s| s.ends_with('\n')) {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn exited_shim_keeps_sleeping_worker_stoppable() {
    let Some(c) = in_fixture("exited_shim_keeps_sleeping_worker_stoppable") else {
        return;
    };
    let storage = &c.sources.storage;
    tool(
        c,
        "fixture-shim",
        r#"
        /bin/sleep 5 </dev/null >/dev/null 2>&1 &
        echo "$!" > "$HOME/worker"
        exit 0
    "#,
    );
    let mut task = tokio::spawn(async move { storage.run(c, "fixture-shim", "shim").await });
    wait_for_file("worker").await;
    let worker = fs::read_to_string(home().join("worker"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // The worker is orphaned once the shim exits, even while the shim is unreaped.
    timeout(Duration::from_secs(2), async {
        while libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(worker, 0)
            .unwrap()
            .pbi_ppid
            != 1
        {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        timeout(Duration::from_millis(100), &mut task)
            .await
            .is_err()
    );
    assert!(storage.tools.stop("shim"));
    assert_eq!(task.await.unwrap().unwrap()["stopped"], true);
    assert_eq!(unsafe { libc::kill(worker, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[tokio::test]
async fn early_stop_prevents_spawn_and_is_scoped_to_its_step() {
    let Some(c) = in_fixture("early_stop_prevents_spawn_and_is_scoped_to_its_step") else {
        return;
    };
    let storage = &c.sources.storage;
    tool(c, "fixture-mark", r#"echo ran > "$HOME/ran""#);
    storage
        .action(c, "stopClean", &json!({"step":"early"}))
        .await
        .unwrap();
    let result = storage
        .action(c, "run", &json!({"step":"early","id":"fixture-mark"}))
        .await
        .unwrap();
    assert_eq!(result["stopped"], true);
    assert!(!home().join("ran").exists());
    let item = storage.st.lock().unwrap().items[0].clone();
    assert_eq!(item.size, 1234);
    assert!(item.blocked.is_none());
    storage
        .action(c, "run", &json!({"step":"other","id":"fixture-mark"}))
        .await
        .unwrap();
    assert!(home().join("ran").is_file());
}

#[tokio::test]
async fn stop_grants_grace_then_kills_a_term_ignoring_descendant() {
    let Some(c) = in_fixture("stop_grants_grace_then_kills_a_term_ignoring_descendant") else {
        return;
    };
    let storage = &c.sources.storage;
    tool(
        c,
        "fixture-group",
        r#"
        trap 'echo term > "$HOME/term"; exit 0' TERM
        /bin/sh -c 'trap "" TERM; echo $$ > "$HOME/stubborn"; exec /bin/sleep 86400' </dev/null >/dev/null 2>&1 &
        wait
    "#,
    );
    let task = tokio::spawn(async move {
        storage
            .action(c, "run", &json!({"id":"fixture-group","step":"group"}))
            .await
    });
    wait_for_file("stubborn").await;
    let pid = fs::read_to_string(home().join("stubborn"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let started = std::time::Instant::now();
    assert!(storage.tools.stop("group"));
    wait_for_file("term").await;
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
    assert_eq!(
        timeout(Duration::from_secs(8), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap()["stopped"],
        true
    );
    assert!(started.elapsed() >= Duration::from_millis(4800));
    timeout(Duration::from_secs(1), async {
        while unsafe { libc::kill(pid, 0) } == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[tokio::test]
async fn manual_and_weekly_tools_can_progress_past_120_seconds() {
    let Some(c) = in_fixture("manual_and_weekly_tools_can_progress_past_120_seconds") else {
        return;
    };
    assert_eq!(tool::OVERALL_LIMIT, Duration::from_secs(600));
    for (name, step) in [("fixture-manual", "manual"), ("fixture-weekly", "")] {
        let script = format!(
            r#"
            echo progress
            marker="$HOME/{name}"
            echo ready > "$marker"
            while [ ! -e "$marker.go" ]; do /bin/sleep 0.02; done
            echo finished
        "#
        );
        tool(c, name, &script);
        let storage = &c.sources.storage;
        let task = tokio::spawn(async move { storage.run(c, name, step).await });
        wait_for_file(name).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(121)).await;
        // Poll the tool deadline while the fixture still owns both pipes.
        tokio::task::yield_now().await;
        tokio::time::resume();
        fs::write(home().join(format!("{name}.go")), "").unwrap();
        let result = timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(result["freed"].is_u64());
    }
}

#[tokio::test]
async fn docker_prune_uses_reported_bytes_in_results_and_history() {
    let Some(c) = in_fixture("docker_prune_uses_reported_bytes_in_results_and_history") else {
        return;
    };
    let storage = &c.sources.storage;
    for (output, reported) in [
        ("Total reclaimed space: 1.2GB", Some(1_200_000_000)),
        ("Total reclaimed space: 0B", Some(0)),
        ("Total reclaimed space: 512.3MB", Some(512_300_000)),
        ("No summary", None),
    ] {
        assert_eq!(docker_reclaimed(output.as_bytes()), reported);
        let script = format!(
            "echo '{output}'\ni=0; while [ $i -lt 300 ]; do echo 'more output'; i=$((i+1)); done"
        );
        tool(c, "fixture-docker", &script);
        storage.st.lock().unwrap().items[0].id = "docker:images".into();
        let result = storage.run(c, "docker:images", "vm").await.unwrap();
        let bytes = reported.unwrap_or(1234);
        assert_eq!(result["freed"], bytes);
        assert_eq!(entries(c).last().unwrap()["freed"], bytes);
        assert_eq!(
            freed_log(c, 0)["log"].as_array().unwrap().last().unwrap()[1],
            bytes
        );
    }
}

#[tokio::test]
async fn docker_builder_prune_uses_tabbed_total() {
    let Some(c) = in_fixture("docker_builder_prune_uses_tabbed_total") else { return };
    let storage = &c.sources.storage;
    for (size, bytes) in [("0B", 0), ("1.5GB", 1_500_000_000)] {
        let script = format!(r#"test "$*" = 'builder prune -a -f' && printf 'Total:\t%s\n' '{size}'"#);
        tool(c, "fixture-docker", &script);
        {
            let mut st = storage.st.lock().unwrap();
            let item = st.items.last_mut().unwrap();
            item.id = "docker:build".into();
            item.how = How::Command(["fixture-docker", "builder", "prune", "-a", "-f"].map(String::from).into());
        }
        let result = storage.run(c, "docker:build", "builder").await.unwrap();
        assert_eq!(result["freed"], bytes);
        assert_eq!(entries(c).last().unwrap()["freed"], bytes);
    }
}

#[test]
fn rescan_block_survives_restore_until_a_new_scan() {
    let Some(c) = in_fixture("rescan_block_survives_restore_until_a_new_scan") else { return };
    let h = home();
    let cache = h.join(".cache/uv");
    fs::create_dir_all(&cache).unwrap();
    let snapshot = c.data.join(MAP);
    let scan = |at| {
        walk::walk(h.to_str().unwrap(), &[], &Progress::default())
            .save(&snapshot, [at, 1, 0]).unwrap();
    };
    let restore = || {
        let (tree, [at, took, _]) = Tree::load(&snapshot).unwrap();
        let items = findings(&tree, h.to_str().unwrap(), at, &[], |bin| bin == "uv");
        let storage = Storage::default();
        assert!(storage.restored(&c.data, Arc::new(tree), items, at, took));
        storage
    };

    fs::write(cache.join("entry"), vec![1; 8192]).unwrap();
    scan(100);
    restore().mark_for_rescan(&c.data, "cache:uv").unwrap();
    let item = restore().st.into_inner().unwrap().items.remove(0);
    assert_eq!(item.id, "cache:uv");
    assert_eq!(item.blocked.as_deref(), Some("Scan again to measure what remains"));
    assert_eq!(item.size, 0);

    fs::write(cache.join("entry"), vec![1; 32768]).unwrap();
    scan(200);
    let fresh = restore().st.into_inner().unwrap().items.remove(0);
    assert_eq!(fresh.id, item.id);
    assert!(fresh.blocked.is_none());
    assert!(fresh.size >= 32768);
}

#[tokio::test]
async fn interrupted_prune_needs_rescan_and_preserves_map() {
    let Some(c) = in_fixture("interrupted_prune_needs_rescan_and_preserves_map") else {
        return;
    };
    let storage = &c.sources.storage;
    let dir = home().join("store");
    fs::create_dir_all(dir.join("old")).unwrap();
    fs::write(dir.join("old/download"), "removed on Stop").unwrap();
    tool(
        c,
        "fixture-partial",
        r#"
        trap '/bin/rm "$HOME/store/old/download"; exit 0' TERM
        echo ready > "$HOME/ready"
        /bin/sleep 86400 &
        wait
    "#,
    );
    let tree = walk::walk(home().to_str().unwrap(), &[], &Progress::default());
    let old_size = tree.size(dir.to_str().unwrap()).unwrap();
    let old_root = tree.nodes[0].size;
    {
        let mut st = storage.st.lock().unwrap();
        st.items[0].path = Some(dir.to_str().unwrap().into());
        st.items[0].size = old_size;
        st.tree = Some(Arc::new(tree));
    }
    let task = tokio::spawn(async move { storage.run(c, "fixture-partial", "partial").await });
    wait_for_file("ready").await;
    assert!(storage.tools.stop("partial"));
    assert_eq!(task.await.unwrap().unwrap()["stopped"], true);
    assert!(!dir.join("old/download").exists());

    // A simulator prune has no single path. Exercise its deadline with an exited shim.
    tool(
        c,
        "fixture-simulators",
        r#"
        /bin/sleep 10 </dev/null >/dev/null 2>&1 &
        echo ready > "$HOME/simulator-ready"
    "#,
    );
    storage.st.lock().unwrap().items.last_mut().unwrap().id = "xcode:unavailable".into();
    let task = tokio::spawn(async move { storage.run(c, "xcode:unavailable", "simulators").await });
    wait_for_file("simulator-ready").await;
    tokio::time::pause();
    tokio::time::advance(tool::OVERALL_LIMIT).await;
    tokio::time::resume();
    assert!(task.await.unwrap().unwrap_err().msg.contains("timed out"));

    let st = storage.st.lock().unwrap();
    let tree = st.tree.as_ref().unwrap();
    for id in ["fixture-partial", "xcode:unavailable"] {
        let item = st.items.iter().find(|i| i.id == id).unwrap();
        assert_eq!(
            item.blocked.as_deref(),
            Some("Scan again to measure what remains")
        );
        assert_eq!(item.size, 0);
    }
    assert_eq!(tree.size(dir.to_str().unwrap()), Some(old_size));
    assert_eq!(tree.nodes[0].size, old_root);
    assert!(tree.find(dir.join("old").to_str().unwrap()).is_some());
}

/// Cleaning a folder whose blocks other folders share can leave them the only names: what those
/// free is unknown until a scan, so they say so instead of a stale number
#[tokio::test]
async fn cleaning_shared_blocks_marks_partners_for_rescan() {
    let Some(c) = in_fixture("cleaning_shared_blocks_marks_partners_for_rescan") else { return };
    let h = home();
    for d in ["a/node_modules", "b/node_modules", "own"] { fs::create_dir_all(h.join(d)).unwrap(); }
    fs::write(h.join("a/node_modules/f"), vec![1u8; 30 << 20]).unwrap();
    fs::hard_link(h.join("a/node_modules/f"), h.join("b/node_modules/f")).unwrap();
    fs::write(h.join("own/g"), vec![2u8; 30 << 20]).unwrap();
    let tree = walk::walk(h.to_str().unwrap(), &[], &Progress::default());
    let p = |s: &str| format!("{}/{s}", h.display());
    let item = |path: String| { let i = tree.find(&path).unwrap() as usize; Item { id: path.clone(), group: "builds", title: path.clone(), path: Some(path), size: tree.nodes[i].size,
        shared: tree.nodes[i].shared, how: How::Delete, after: String::new(), pick: false, age: None, blocked: None } };
    let (a, b, own) = (item(p("a/node_modules")), item(p("b/node_modules")), item(p("own")));
    assert_eq!((a.size, b.size, own.shared), (0, 0, 0));
    assert!(a.shared >= 30 << 20 && b.shared >= 30 << 20);
    let storage = &c.sources.storage;
    { let mut st = storage.st.lock().unwrap(); (st.tree, st.items, st.at) = (Some(Arc::new(tree)), vec![a.clone(), b, own.clone()], 7); }
    storage.forget(&p("a/node_modules"), a.size);
    let st = storage.st.lock().unwrap();
    let left = |id: &str| st.items.iter().find(|i| i.id == id).unwrap().clone();
    let b = left(&p("b/node_modules"));
    assert!(b.blocked.is_some() && (b.size, b.shared) == (0, 0), "b now frees the file, but only a scan can say: {b:?}");
    assert_eq!(left(&p("own")), own, "not shared: unchanged");
    assert_eq!(rescan_marks(&c.data).unwrap().get(&p("b/node_modules")), Some(&7));
}

/// Part of a listed folder going to the Trash: what the rest frees is only known from a scan,
/// also when the part's bytes were shared inside that folder
#[tokio::test]
async fn removing_part_of_a_shared_folder_asks_for_a_rescan() {
    let Some(c) = in_fixture("removing_part_of_a_shared_folder_asks_for_a_rescan") else { return };
    let h = home();
    let p = |s: &str| format!("{}/{s}", h.display());
    for d in ["app/target/deps", "app/target/lib", "wt"] { fs::create_dir_all(h.join(d)).unwrap(); }
    fs::write(h.join("app/target/deps/bin"), vec![1u8; 30 << 20]).unwrap();
    fs::hard_link(h.join("app/target/deps/bin"), h.join("app/target/bin")).unwrap();
    fs::write(h.join("app/target/lib/l"), vec![2u8; 25 << 20]).unwrap();
    fs::hard_link(h.join("app/target/lib/l"), h.join("wt/l")).unwrap();
    let tree = walk::walk(h.to_str().unwrap(), &[], &Progress::default());
    let n = &tree.nodes[tree.find(&p("app/target")).unwrap() as usize];
    let item = Item { id: "t".into(), group: "builds", title: "t".into(), path: Some(p("app/target")), size: n.size, shared: n.shared, how: How::Delete, after: String::new(), pick: true, age: None, blocked: None };
    assert!(item.shared >= 25 << 20);
    let storage = &c.sources.storage;
    { let mut st = storage.st.lock().unwrap(); (st.tree, st.items, st.at) = (Some(Arc::new(tree)), vec![item], 7); }
    storage.forget(&p("app/target/deps"), storage.size_of(&p("app/target/deps")));
    assert_eq!(storage.st.lock().unwrap().items[0].blocked.as_deref(), Some("Scan again to measure what remains"));
    assert!(storage.clean_item(c, "t", "", || Some(0)).await.is_err());
    assert!(h.join("app/target/bin").exists());
}

/// What goes from the map leaves the same map, counts and list a new scan would give
#[tokio::test]
async fn forgetting_matches_a_new_scan() {
    let Some(c) = in_fixture("forgetting_matches_a_new_scan") else { return };
    let h = home();
    let p = |s: &str| format!("{}/{s}", h.display());
    fs::create_dir_all(h.join("Library/Caches/Big/sub")).unwrap();
    for (f, mb) in [("one.bin", 60), ("two.bin", 70), ("sub/three.bin", 50)] { fs::write(h.join("Library/Caches/Big").join(f), vec![1u8; mb << 20]).unwrap(); }
    for i in 0..9 { fs::write(h.join(format!("Library/Caches/Big/sub/{i}")), "x").unwrap(); }
    let storage = &c.sources.storage;
    let look = || { let t = walk::walk(h.to_str().unwrap(), &[], &Progress::default()); let i = findings(&t, h.to_str().unwrap(), now_ms(), &[], |_| true); (t, i) };
    let (tree, items) = look();
    { let mut st = storage.st.lock().unwrap(); (st.tree, st.items, st.at) = (Some(Arc::new(tree)), items, 7); }
    let seen = |t: &Tree, items: &[Item]| (["", "/Library/Caches", "/Library/Caches/Big"].map(|d| { let n = &t.nodes[t.find(&format!("{}{d}", h.display())).unwrap() as usize]; (n.size, n.files) }), items.iter().map(|i| (i.id.clone(), i.size)).collect::<Vec<_>>());
    for gone in ["Library/Caches/Big/one.bin", "Library/Caches/Big/sub"] {
        let size = storage.size_of(&p(gone));
        if h.join(gone).is_dir() { fs::remove_dir_all(h.join(gone)).unwrap() } else { fs::remove_file(h.join(gone)).unwrap() }
        storage.forget(&p(gone), size);
        let (tree, mut items) = look();
        // under the 100 MB a scan lists at, but on the list until then: its size is still the folder's
        if items.is_empty() { items = storage.st.lock().unwrap().items.clone(); items[0].size = tree.size(&p("Library/Caches/Big")).unwrap(); }
        let st = storage.st.lock().unwrap();
        assert_eq!(seen(st.tree.as_ref().unwrap(), &st.items), seen(&tree, &items), "{gone}");
    }
    fs::write(h.join("Library/Caches/Big/new.bin"), vec![1u8; 2 << 20]).unwrap();
    storage.remember(&p("Library/Caches/Big/new.bin"), 2 << 20, 1);
    let st = storage.st.lock().unwrap();
    assert_eq!(st.tree.as_ref().unwrap().nodes[0].files, look().0.nodes[0].files);
}

/// A deleted folder frees what it held right then: not what an old scan saw, and not what the
/// rest of the Mac freed meanwhile. What goes to the Trash frees nothing yet
#[tokio::test]
async fn a_delete_reports_what_the_folder_held() {
    let Some(c) = in_fixture("a_delete_reports_what_the_folder_held") else { return };
    let h = home();
    let storage = &c.sources.storage;
    for (name, how, want) in [("grown", How::Delete, 5u64 << 20), ("binned", How::Trash, 0)] {
        fs::create_dir_all(h.join(name)).unwrap();
        fs::write(h.join(name).join("a"), vec![1u8; 2 << 20]).unwrap();
        map_now(c);
        let path = h.join(name).to_string_lossy().into_owned();
        storage.st.lock().unwrap().items.push(Item { id: name.into(), group: "caches", title: name.into(), size: 2 << 20, shared: 0, path: Some(path), how, after: String::new(), pick: true, age: None, blocked: None });
        fs::write(h.join(name).join("since"), vec![1u8; 3 << 20]).unwrap();
        let mut free = [0, 9 << 30].into_iter(); // something else gives back 9 GB meanwhile
        let r = storage.clean_item(c, name, "", || free.next()).await.unwrap();
        assert_eq!(r["freed"], want, "{name}");
        assert_eq!(entries(c).pop().unwrap()["freed"], want);
    }
    let log = freed_log(c, 0);
    assert_eq!(log["log"].as_array().unwrap().iter().map(|v| v[1].as_u64().unwrap()).collect::<Vec<_>>(), [5 << 20]);
    // a file another folder also names stays on the disk: not freed
    for d in ["linked", "keeps"] { fs::create_dir_all(h.join(d)).unwrap(); }
    fs::write(h.join("linked/own"), vec![1u8; 2 << 20]).unwrap();
    fs::write(h.join("linked/both"), vec![1u8; 4 << 20]).unwrap();
    fs::hard_link(h.join("linked/both"), h.join("keeps/both")).unwrap();
    map_now(c);
    let path = h.join("linked").to_string_lossy().into_owned();
    storage.st.lock().unwrap().items.push(Item { id: "linked".into(), group: "caches", title: "linked".into(), size: 2 << 20, shared: 4 << 20, path: Some(path), how: How::Delete, after: String::new(), pick: true, age: None, blocked: None });
    assert_eq!(storage.clean_item(c, "linked", "", || Some(0)).await.unwrap()["freed"], 2u64 << 20);
    assert!(h.join("keeps/both").exists());
}

#[tokio::test]
async fn quick_look_restarted_runs_once_and_skips_symlinks() {
    let Some(c) = in_fixture("quick_look_restarted_runs_once_and_skips_symlinks") else { return };
    let h = home();
    fs::create_dir_all(h.join(".gradle/caches/modules")).unwrap();
    fs::write(h.join(".gradle/caches/modules/jar"), vec![1u8; 25 << 20]).unwrap();
    // a project root that is a symlink back into the caches: walking it would count them twice
    std::os::unix::fs::symlink(h.join(".gradle"), h.join("code")).unwrap();
    let s = &c.sources.storage;
    s.quick_look(c);
    s.action(c, "stop", &json!({})).await.unwrap();
    s.quick_look(c);
    let (mut seen, mut last) = (vec![], 0);
    timeout(Duration::from_secs(20), async {
        loop {
            let (running, n) = { let q = s.quick.lock().unwrap(); (q.running, q.found) };
            assert!(n >= last, "the number only grows: {last} then {n}");
            last = n;
            seen.push(running);
            if !running { break; }
            sleep(Duration::from_millis(5)).await;
        }
    }).await.unwrap();
    sleep(Duration::from_millis(300)).await; // a stale look, if any, would write now
    let (running, n) = { let q = s.quick.lock().unwrap(); (q.running, q.found) };
    assert!(!running);
    assert!((25 << 20..26 << 20).contains(&n), "the cache once, not again through ~/code: {n}");
}

#[tokio::test]
async fn quick_look_sizes_a_root_item_like_the_full_scan() {
    let Some(c) = in_fixture("quick_look_sizes_a_root_item_like_the_full_scan") else { return };
    let h = home();
    fs::create_dir_all(h.join(".gradle/caches")).unwrap();
    fs::create_dir_all(h.join("elsewhere")).unwrap();
    fs::write(h.join(".gradle/caches/own"), vec![1u8; 10 << 20]).unwrap();
    // shared with a folder outside the cache: held, not freed
    fs::write(h.join(".gradle/caches/linked"), vec![2u8; 15 << 20]).unwrap();
    fs::hard_link(h.join(".gradle/caches/linked"), h.join("elsewhere/linked")).unwrap();
    let hs = h.to_string_lossy().into_owned();
    let full = walk::walk_open(&hs, &[], &[format!("{hs}/.gradle")], &Progress::default());
    let mut want = findings(&full, &hs, now_ms(), &[], |_| true);
    settle(&mut want);
    let want: u64 = want.iter().map(|i| i.size).sum();
    assert!((10 << 20..11 << 20).contains(&want), "{want}");
    let s = &c.sources.storage;
    s.quick_look(c);
    timeout(Duration::from_secs(20), async { while s.quick.lock().unwrap().running { sleep(Duration::from_millis(5)).await; } }).await.unwrap();
    assert_eq!(s.quick.lock().unwrap().found, want, "frees what the full scan says, held bytes kept");
}

#[test]
fn delete_preserves_staging_sibling_on_retry() {
    let Some(_) = in_fixture("delete_preserves_staging_sibling_on_retry") else { return };
    let target = home().join("node_modules");
    let sibling = home().join(".node_modules.hunt-deleting");
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("keep"), b"mine").unwrap();
    for _ in 0..2 {
        fs::create_dir(&target).unwrap();
        delete(&target).unwrap();
        assert!(!target.exists());
        assert_eq!(fs::read(sibling.join("keep")).unwrap(), b"mine");
    }
}

#[test]
fn delete_reclaims_only_tagged_staging() {
    let root = tempfile::tempdir().unwrap();
    let build = root.path().join("build");
    let untagged = root.path().join(".build.hunt-deleting-42-2");
    let target = root.path().join("out");
    for dir in [&build, &untagged, &target] {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("file"), "content").unwrap();
    }
    // Simulate a crash after staging and before removal.
    let tagged = stage_delete(&build).unwrap();
    assert!(tagged.file_name().unwrap().to_string_lossy().starts_with(".build.hunt-deleting-"));
    assert_eq!(xattr::get(&tagged, "com.hunt.staging").unwrap().as_deref(), Some(&b"1"[..]));
    let exited = root.path().join(".build.hunt-deleting-2147483647-1");
    fs::rename(tagged, &exited).unwrap();
    delete(&target).unwrap();
    assert!(!exited.exists());
    assert_eq!(fs::read(untagged.join("file")).unwrap(), b"content");
}

#[test]
fn unsupported_exclusive_rename_checks_destination() {
    let fixture = tempfile::tempdir().unwrap();
    for errno in [libc::ENOTSUP, libc::EINVAL] {
        let rename = |from: &Path, to: &Path| rename_exclusive_with(from, to, |_, _| Err(std::io::Error::from_raw_os_error(errno)));
        let from = fixture.path().join("source");
        let to = fixture.path().join("dest");
        fs::create_dir(&from).unwrap();
        std::os::unix::fs::symlink("absent", &to).unwrap();
        assert_eq!(rename(&from, &to).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_link(&to).unwrap(), Path::new("absent"));
        fs::remove_file(&to).unwrap();
        rename(&from, &to).unwrap();
        assert!(to.is_dir() && !from.exists());
        fs::remove_dir(&to).unwrap();
    }
}

#[test]
fn round3_delete_accepts_unsupported_attributes() {
    for errno in [libc::ENOTSUP, libc::ENOENT] {
        let root = tempfile::tempdir().unwrap();
        let item = root.path().join("build");
        fs::create_dir(&item).unwrap();
        let staged = stage_delete_with(&item, |_| Err(std::io::Error::from_raw_os_error(errno))).unwrap();
        assert_eq!(xattr::get(&staged, STAGING_ATTR).unwrap(), None);
        fs::remove_dir_all(staged).unwrap();
    }
}

#[test]
fn round3_link_items_are_untagged_and_delete_even_when_dangling() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target");
    let link = root.path().join("link");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep"), "content").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let staged = stage_delete(&link).unwrap();
    assert_eq!(xattr::get(&staged, STAGING_ATTR).unwrap(), None);
    fs::rename(staged, &link).unwrap();
    delete(&link).unwrap();
    assert_eq!(fs::read(target.join("keep")).unwrap(), b"content");
    assert_eq!(xattr::get(&target, STAGING_ATTR).unwrap(), None);
    std::os::unix::fs::symlink(root.path().join("absent"), &link).unwrap();
    delete(&link).unwrap();
    assert!(fs::symlink_metadata(&link).is_err());
}

#[test]
fn round3_staging_requires_a_file_name() {
    assert_eq!(stage_delete(Path::new("")).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn round3_legacy_leftover_is_offered_for_manual_clean() {
    let root = tempfile::tempdir().unwrap();
    let h = root.path().to_str().unwrap();
    let path = root.path().join("project/.target.hunt-deleting");
    fs::create_dir_all(&path).unwrap();
    let tree = walk::walk(h, &[], &Progress::default());
    let mut items = findings(&tree, h, now_ms(), &[], |_| true);
    settle(&mut items);
    let item = items.iter().find(|i| i.path.as_deref() == path.to_str()).unwrap();
    assert_eq!(item.title, "Leftover from an interrupted Hunt clean");
    assert!(!item.pick);
    assert!(path.is_dir());
}

#[test]
fn parallel_delete_can_finish_while_another_removes_its_tree() {
    use std::sync::mpsc;
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let (done, finished) = mpsc::channel();
    std::thread::scope(|threads| {
        delete_with(&first, |staged| {
            threads.spawn(move || done.send(delete(&second)).unwrap());
            finished.recv_timeout(Duration::from_secs(3)).expect("second delete blocked").unwrap();
            assert!(staged.is_dir());
            remove_staged(staged)
        }).unwrap();
    });
}

#[tokio::test]
async fn destructive_http_actions_keep_their_response_contract() {
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    let Some(_) = in_fixture("destructive_http_actions_keep_their_response_contract") else { return };
    let router = crate::server::router();
    let cookie = crate::auth::cookie(&crate::auth::issue());
    for (route, payload, status, expected) in [
        ("kill/invalid", "junk", 400, json!({"error":"Invalid PID"})),
        ("restart/invalid", "{}", 400, json!({"error":"Invalid PID"})),
        ("sources/home/kill", "[]", 400, json!({"error":"Invalid PID"})),
        ("sources/home/top", "[]", 400, json!({"error":"Invalid action body"})),
        ("sources/apps/kill", "junk", 400, json!({"error":"Invalid action body"})),
        ("sources/home/kill", "junk", 400, json!({"error":"Invalid PID"})),
        ("sources/home/kill", r#"{"pid":"123","force":true}"#, 410, json!({"error":"That process is no longer identifiable in the latest table"})),
        ("sources/storage/trash", r#"{"volume":"/external","path":"/unused"}"#, 400, json!({"error":"Only on the startup disk"})),
        ("sources/storage/run", r#"{"id":"missing","step":"step-1"}"#, 404, json!({"error":"That isn't in the list any more"})),
        ("sources/storage/stopClean", "junk", 400, json!({"error":"Invalid action body"})),
        ("sources/storage/stopClean", r#"{"step":42}"#, 400, json!({"error":"Invalid action body: invalid type: integer `42`, expected a string"})),
        ("sources/storage/stopClean", "{}", 200, json!({"ok":true,"active":false})),
        ("sources/storage/dupesTrash", r#"{"paths":["/unknown",4]}"#, 200, json!({"ok":true,"moved":[],"failed":[{"path":"/unknown","error":"Not in the last search"}]})),
        ("sources/storage/thinSnapshots", r#"{"confirmed":true,"bytes":1000000000}"#, 400, json!({"error":"Snapshot thinning is unavailable on this disk"})),
    ] {
        let req = Request::post(format!("/api/{route}")).header("host", "localhost:4003")
            .header("cookie", &cookie).body(Body::from(payload)).unwrap();
        let response = router.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status().as_u16(), status, "{route}");
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), expected, "{route}");
    }
}

#[test]
fn rescan_marks_keep_their_file_format_across_updates() {
    let dir = tempfile::tempdir().unwrap();
    assert!(rescan_marks(dir.path()).unwrap().is_empty());
    save_rescan_mark(dir.path(), "z", 9).unwrap();
    save_rescan_mark(dir.path(), "a", 12).unwrap();
    save_rescan_mark(dir.path(), "z", 13).unwrap();
    assert_eq!(fs::read(dir.path().join("storage-rescans.json")).unwrap(), br#"{"a":12,"z":13}"#);
}

#[test]
fn volume_scan_admission_preserves_the_active_volume() {
    let storage = Storage::default();
    assert_eq!(storage.begin_volume("/one", "/"), Ok(true));
    assert_eq!(storage.begin_volume("/one", "/"), Ok(false));
    assert_eq!(storage.begin_volume("/two", "/"), Err("Another disk's scan is still finishing. Try again in a moment"));
    assert_eq!(storage.vol_json()["path"], "/one");
    storage.vol.lock().unwrap().running = false;
    assert_eq!(storage.begin_volume("/two", "/"), Err("The stopped scan is still finishing. Try again in a moment"));
}

#[test]
fn clean_item_json_retains_command_and_blocked_reason_after_invalidation() {
    let mut item = Item {
        id: "cache:test".into(), group: "caches", title: "Test".into(), path: None,
        size: 50, shared: 3, how: How::Command(vec!["tool".into(), "clean".into()]),
        after: "Downloads again".into(), pick: true, age: Some(123), blocked: None,
    };
    item.require_rescan();
    assert_eq!(item.json(), json!({
        "id":"cache:test", "group":"caches", "title":"Test", "path":null, "size":0, "shared":0,
        "how":"command", "cmd":"tool clean", "after":"Downloads again", "pick":false,
        "age":123, "blocked":"Scan again to measure what remains"
    }));
}

/// 20 seconds of stereo sound as a WAV, and a map that lists it
fn wav(name: &str) -> PathBuf {
    let (rate, secs) = (44_100u32, 20u32);
    let data: Vec<u8> = (0..rate * secs).flat_map(|i| {
        let v = ((i as f32 * 0.0313).sin() * 9000.0 + (i as f32 * 0.171).sin() * 3000.0) as i16;
        [v.to_le_bytes(), (v / 2).to_le_bytes()].concat()
    }).collect();
    let mut f = Vec::with_capacity(data.len() + 44);
    f.extend(b"RIFF"); f.extend((36 + data.len() as u32).to_le_bytes()); f.extend(b"WAVEfmt ");
    f.extend(16u32.to_le_bytes()); f.extend(1u16.to_le_bytes()); f.extend(2u16.to_le_bytes());
    f.extend(rate.to_le_bytes()); f.extend((rate * 4).to_le_bytes()); f.extend(4u16.to_le_bytes()); f.extend(16u16.to_le_bytes());
    f.extend(b"data"); f.extend((data.len() as u32).to_le_bytes()); f.extend(data);
    let p = home().join("Movies").join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, f).unwrap();
    p
}

fn map_now(c: &'static Ctx) {
    let mut st = c.sources.storage.st.lock().unwrap();
    st.restored = true;
    st.at = 1;
    st.tree = Some(Arc::new(walk::walk(home().to_str().unwrap(), &[], &Progress::default())));
}

/// The one job on `name`, once its state is `state`
async fn job(c: &'static Ctx, name: &str, state: &str) -> Value {
    timeout(Duration::from_secs(90), async {
        loop {
            let all = c.sources.storage.compressing();
            let j = all.as_array().unwrap().iter().rfind(|j| j["name"] == name).cloned().unwrap_or_default();
            if j["state"] == state { return j; }
            assert!(!matches!(j["state"].as_str(), Some("failed" | "skipped" | "cancelled" | "done")), "wanted {state}: {j}");
            sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap()
}

fn names(dir: &str) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(home().join(dir)).into_iter().flatten().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

async fn ask(c: &'static Ctx, action: &str, body: Value) -> crate::util::ApiResult<Value> { c.sources.storage.action(c, action, &body).await }

#[tokio::test]
async fn compress_keeps_the_original_until_replace_moves_it_to_the_trash() {
    let Some(c) = in_fixture("compress_keeps_the_original_until_replace_moves_it_to_the_trash") else { return };
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("../native"), c.res.join("native")).unwrap();
    let p = wav("talk.wav");
    let was = fs::read(&p).unwrap();
    map_now(c);
    let try_it = ask(c, "mediaTry", json!({ "path": p, "preset": "smaller", "sheet": "s1" })).await.unwrap();
    assert_eq!(try_it["worth"], true);
    ask(c, "mediaDone", json!({ "sheet": "s1" })).await.unwrap();
    assert!(fs::read_dir(c.data.join("compress")).unwrap().next().is_none(), "a closed sheet leaves nothing");

    let r = ask(c, "compress", json!({ "items": [{ "path": p, "preset": "smaller" }] })).await.unwrap();
    assert_eq!(r["refused"], json!([]));
    let again = ask(c, "compress", json!({ "items": [{ "path": p, "preset": "same" }] })).await.unwrap();
    assert_eq!(again["added"], json!([]), "one job a file at a time");
    let j = job(c, "talk.wav", "done").await;
    assert!(j["made"].as_u64().unwrap() < was.len() as u64 / 2, "{j}");
    assert_eq!(fs::read(&p).unwrap(), was);
    assert_eq!(names("Movies"), ["talk (compressed).m4a", "talk.wav"]);
    assert!(fs::read_dir(c.data.join("compress")).unwrap().next().is_none());

    // the original changed since: both files stay
    let id = &j["id"];
    fs::write(&p, "a newer take").unwrap();
    assert!(ask(c, "compressChoose", json!({ "id": id, "choice": "replace" })).await.is_err());
    assert_eq!(names("Movies"), ["talk (compressed).m4a", "talk.wav"]);

    let q = wav("song.wav");
    map_now(c);
    ask(c, "compress", json!({ "items": [{ "path": q, "preset": "smallest" }] })).await.unwrap();
    let j = job(c, "song.wav", "done").await;
    let twice = json!({ "id": j["id"], "choice": "replace" });
    let (a, b) = tokio::join!(ask(c, "compressChoose", twice.clone()), ask(c, "compressChoose", twice));
    assert!(a.is_ok() && b.is_err(), "a second click does nothing");
    assert_eq!(names("Movies"), ["song.m4a", "talk (compressed).m4a", "talk.wav"]);
    assert_eq!(fs::read(home().join(".Trash/song.wav")).unwrap(), was, "the original is in the Trash, whole");
    let t = c.sources.storage.tree(c).await.unwrap();
    let new = home().join("Movies/song.m4a").to_string_lossy().into_owned();
    use std::os::unix::fs::MetadataExt;
    assert_eq!(t.big_file(&new).map(|b| b.size), Some(fs::metadata(&new).unwrap().blocks() * 512), "the new file is on the map");
    assert!(t.big_file(q.to_str().unwrap()).is_none());
    assert!(c.sources.storage.listed_file(c, &new).await.is_some());
    // the folder swapped for a link: what it leads to was never scanned
    fs::rename(home().join("Movies"), home().join("Elsewhere")).unwrap();
    std::os::unix::fs::symlink(home().join("Elsewhere"), home().join("Movies")).unwrap();
    assert!(c.sources.storage.listed_file(c, &new).await.is_none());
}

#[tokio::test]
async fn compress_skips_what_it_should_and_a_cancel_leaves_nothing() {
    let Some(c) = in_fixture("compress_skips_what_it_should_and_a_cancel_leaves_nothing") else { return };
    // a stand-in for the encoder: half a file, then it hangs, or it makes one no smaller
    fs::create_dir(c.res.join("native")).unwrap();
    let bin = c.res.join("native/hunt-media");
    fs::write(&bin, r#"#!/bin/sh
case "$1" in
probe) echo '{"presets":{"same":{"ext":"m4a"},"smaller":{"ext":"m4a"},"smallest":{"refuse":"No such thing"}}}';;
finish) echo "a newer take" >> "$2"; echo '{"done":true}';;
compress) case "$2$4" in
  *race.wavsame) /usr/bin/head -c 2000000 "$2" > "$3"; echo '{"done":true,"lost":[]}';;
  *holes.wavsame) /usr/bin/head -c 1500000 "$2" > "$3"; echo '{"done":true,"lost":[]}';;
  *same) /bin/cp "$2" "$3"; echo '{"done":true,"lost":[]}';;
  *) echo half > "$3"; echo '{"progress":0.4}'; /bin/sleep 600;; esac;;
esac
"#).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    let (a, linked, open, inside) = (wav("a.wav"), wav("linked.wav"), wav("open.wav"), wav("Holiday.imovielibrary/clip.wav"));
    fs::hard_link(&linked, home().join("Movies/other.wav")).unwrap();
    let (race, holes) = (wav("race.wav"), home().join("Movies/holes.wav"));
    fs::write(&holes, vec![7u8; 1_500_000]).unwrap();
    fs::File::options().write(true).open(&holes).unwrap().set_len(20_000_000).unwrap();
    map_now(c);
    let check = |p: &Path| ask(c, "trashCheck", json!({ "path": p }));
    assert!(check(&a).await.is_ok() && check(&inside).await.is_err(), "nothing leaves a library through the bin");

    // Discard takes the copy off a map that has it; Replace backs off when an editor saves meanwhile
    ask(c, "compress", json!({ "items": [{ "path": holes, "preset": "same" }, { "path": race, "preset": "same" }] })).await.unwrap();
    assert!(job(c, "holes.wav", "skipped").await["note"].as_str().unwrap().contains("on disk"));
    let (j, copy) = (job(c, "race.wav", "done").await, home().join("Movies/race (compressed).m4a"));
    let (raced, saved) = (ask(c, "compressChoose", json!({ "id": j["id"], "choice": "replace" })).await, fs::read(&race).unwrap());
    assert!(raced.is_err() && saved.ends_with(b"a newer take\n") && copy.exists(), "{raced:?}");
    map_now(c);
    assert!(c.sources.storage.size_of(copy.to_str().unwrap()) > 0);
    ask(c, "compressChoose", json!({ "id": j["id"], "choice": "discard" })).await.unwrap();
    assert_eq!((copy.exists(), c.sources.storage.size_of(copy.to_str().unwrap())), (false, 0));
    let before = names("Movies");
    let r = ask(c, "compress", json!({ "items": [{ "path": linked, "preset": "same" }, { "path": inside, "preset": "same" }, { "path": home().join("../outside"), "preset": "same" }, { "path": a, "preset": "x; rm" }] })).await.unwrap();
    assert_eq!((r["added"].as_array().unwrap().len(), r["refused"].as_array().unwrap().len()), (0, 4), "{r}");

    let mut holder = std::process::Command::new("/bin/sleep").arg("60").stdin(fs::File::open(&open).unwrap()).spawn().unwrap();
    ask(c, "compress", json!({ "items": [{ "path": open, "preset": "same" }] })).await.unwrap();
    let held = job(c, "open.wav", "skipped").await;
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert!(held["note"].as_str().unwrap().contains("open"), "{held}");

    ask(c, "compress", json!({ "items": [{ "path": a, "preset": "same" }] })).await.unwrap();
    assert!(job(c, "a.wav", "skipped").await["note"].as_str().unwrap().contains("smaller"));

    ask(c, "compress", json!({ "items": [{ "path": a, "preset": "smaller" }, { "path": open, "preset": "smaller" }] })).await.unwrap();
    let j = job(c, "a.wav", "working").await;
    let waiting = job(c, "open.wav", "waiting").await;
    ask(c, "compressChoose", json!({ "id": waiting["id"], "choice": "cancel" })).await.unwrap();
    timeout(Duration::from_secs(20), async { while fs::read_dir(c.data.join("compress")).unwrap().next().is_none() { sleep(Duration::from_millis(10)).await; } }).await.unwrap();
    let made = fs::read_dir(c.data.join("compress")).unwrap().next().unwrap().unwrap();
    assert_eq!(made.metadata().unwrap().permissions().mode() & 0o777, 0o700, "a private file's copy stays private");
    ask(c, "compressChoose", json!({ "id": j["id"], "choice": "cancel" })).await.unwrap();
    job(c, "a.wav", "cancelled").await;
    assert!(fs::read_dir(c.data.join("compress")).unwrap().next().is_none(), "no half file");
    assert_eq!(names("Movies"), before);
    ask(c, "compressChoose", json!({ "choice": "clear" })).await.unwrap();
    assert_eq!(c.sources.storage.compressing(), json!([]));
}

#[test]
fn a_crash_leaves_no_half_files_and_a_live_hunt_keeps_its_own() {
    let Some(c) = in_fixture("a_crash_leaves_no_half_files_and_a_live_hunt_keeps_its_own") else { return };
    let (d, mine) = (c.data.join("compress"), format!("{}-job5", std::process::id()));
    // a pid no process has: past macOS's highest
    fs::create_dir_all(d.join("999999-job4")).unwrap();
    fs::write(d.join("999999-job4/new.mov"), "half").unwrap();
    fs::create_dir_all(d.join(&mine)).unwrap();
    fs::write(d.join("notes.txt"), "not a job").unwrap();
    super::compress::reclaim(&c.data);
    let mut left: Vec<_> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, [mine, "notes.txt".into()]);
}

#[tokio::test]
async fn nothing_goes_while_a_disk_is_mounted_inside() {
    let Some(c) = in_fixture("nothing_goes_while_a_disk_is_mounted_inside") else { return };
    let app = home().join("code/app");
    let mnt = app.join("target/mnt");
    fs::create_dir_all(&mnt).unwrap();
    fs::create_dir_all(app.join(".git")).unwrap();
    fs::write(app.join("Cargo.toml"), "").unwrap();
    fs::write(app.join("target/obj"), vec![1u8; 25 << 20]).unwrap();
    fs::write(mnt.join("precious.txt"), "only copy").unwrap();
    super::volumes::MOUNTED.lock().unwrap().push(mnt.clone());
    map_now(c);
    let t = c.sources.storage.st.lock().unwrap().tree.clone().unwrap();
    let mut items = findings(&t, home().to_str().unwrap(), now_ms(), &[], |_| false);
    settle(&mut items);
    let id = items[0].id.clone();
    c.sources.storage.st.lock().unwrap().items = items;
    let why = |e: crate::util::ApiErr| assert!(e.msg.contains("mounted inside it"), "{}", e.msg);
    why(c.sources.storage.clean_item(c, &id, "", || Some(0)).await.unwrap_err());
    // the bin says so before it takes it, for the folder and any above it
    for p in [app.join("target"), app.clone()] { for a in ["trashCheck", "trash"] { why(ask(c, a, json!({ "path": p })).await.unwrap_err()); } }
    assert!(delete(&app.join("target")).is_err(), "the delete itself refuses too");
    assert!(mnt.join("precious.txt").exists() && app.join("target/obj").exists(), "nothing touched");
    assert_eq!(fs::read_dir(&app).unwrap().count(), 3, "nothing renamed aside");
    // the mounted folder's neighbours are fine
    super::volumes::MOUNTED.lock().unwrap()[0] = home().join("code/app2/mnt");
    c.sources.storage.clean_item(c, &id, "", || Some(0)).await.unwrap();
    assert!(!app.join("target").exists());
}

#[tokio::test]
async fn an_ide_cache_goes_without_its_local_history() {
    let Some(c) = in_fixture("an_ide_cache_goes_without_its_local_history") else { return };
    let caches = home().join("Library/Caches");
    let put = |p: &str, mb: usize| { let p = caches.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, vec![1u8; mb << 20]).unwrap(); };
    for (ide, mb) in [("JetBrains/IntelliJIdea2026.1", 30), ("Google/AndroidStudio2026.1", 120)] {
        put(&format!("{ide}/index/a"), mb);
        put(&format!("{ide}/LocalHistory/changes.storageData"), 40);
    }
    put("JetBrains/old/b", 1);
    map_now(c);
    let t = c.sources.storage.st.lock().unwrap().tree.clone().unwrap();
    let h = home();
    let open = [("IntelliJ IDEA".to_string(), "com.jetbrains.intellij".to_string()), ("Android Studio".into(), "com.google.android.studio".into())];
    let mut items = findings(&t, h.to_str().unwrap(), now_ms(), &open, |_| false);
    assert_eq!(items.iter().map(|i| i.blocked.clone().unwrap()).collect::<Vec<_>>(), ["Quit IntelliJ IDEA first", "Quit Android Studio first"]);
    for i in &mut items { i.blocked = None; }
    c.sources.storage.st.lock().unwrap().items = items.clone();
    for (i, mb, dir) in [(&items[0], 31u64, "JetBrains"), (&items[1], 120, "Google")] {
        assert!(!i.pick && i.after.contains("Local History stays"), "{i:?}");
        assert_eq!(i.size >> 20, mb, "only what goes is counted");
        let r = c.sources.storage.clean_item(c, &i.id, "", || Some(0)).await.unwrap();
        assert_eq!(r["freed"].as_u64().unwrap() >> 20, mb);
        // off the map, the history still on it
        assert_eq!(c.sources.storage.size_of(caches.join(dir).to_str().unwrap()) >> 20, 40);
    }
    assert!(c.sources.storage.st.lock().unwrap().items.is_empty());
    for ide in ["JetBrains/IntelliJIdea2026.1", "Google/AndroidStudio2026.1"] {
        assert_eq!(names(&format!("Library/Caches/{ide}")), ["LocalHistory"]);
        assert_eq!(fs::metadata(caches.join(ide).join("LocalHistory/changes.storageData")).unwrap().len(), 40 << 20);
    }
    assert_eq!(names("Library/Caches/JetBrains"), ["IntelliJIdea2026.1"]);
}

#[test]
fn a_cache_that_became_a_link_loses_only_the_link() {
    let tmp = tempfile::tempdir().unwrap();
    let (other, cache) = (tmp.path().join("other"), tmp.path().join("JetBrains"));
    fs::create_dir_all(other.join("ide/LocalHistory")).unwrap();
    fs::write(other.join("ide/work"), "x").unwrap();
    std::os::unix::fs::symlink(&other, &cache).unwrap();
    let kept = super::remove::histories(&cache).unwrap();
    super::remove::delete_around(&cache, &kept, &mut vec![]).unwrap();
    assert!(cache.symlink_metadata().is_err() && other.join("ide/work").exists());
}

async fn find_dupes(c: &'static Ctx) -> Value {
    map_now(c);
    ask(c, "dupes", json!({ "start": true })).await.unwrap();
    timeout(Duration::from_secs(30), async { loop { let r = ask(c, "dupes", json!({})).await.unwrap(); if r["running"] == false { return r; } sleep(Duration::from_millis(20)).await; } }).await.unwrap()
}

#[tokio::test]
async fn duplicates_and_the_bin_leave_whats_inside_a_document() {
    let Some(c) = in_fixture("duplicates_and_the_bin_leave_whats_inside_a_document") else { return };
    let bands = home().join("Documents/Backup.sparsebundle/bands");
    let put = |p: &Path| { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, vec![7u8; 2 << 20]).unwrap(); p.to_string_lossy().into_owned() };
    let (a, _) = (put(&bands.join("1a")), put(&bands.join("1b")));
    let (keep, copy) = (put(&home().join("Pictures/p.jpg")), put(&home().join("Pictures/copy.jpg")));
    let r = find_dupes(c).await;
    let files: Vec<&str> = r["groups"][0]["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert!(files.len() == 2 && files.contains(&&*keep) && files.contains(&&*copy), "{files:?}");
    // a search from before the rule: the move refuses it as well
    c.sources.storage.dupes.lock().unwrap().2[0].files.push((a.clone(), 0, false, 2 << 20));
    let r = ask(c, "dupesTrash", json!({ "paths": [a] })).await.unwrap();
    assert!(r["moved"] == json!([]) && r["failed"][0]["error"].as_str().unwrap().contains("Part of Backup.sparsebundle"), "{r}");
    assert!(ask(c, "trash", json!({ "path": bands })).await.unwrap_err().msg.contains("Part of Backup.sparsebundle"), "a folder inside it too");
    assert_eq!(fs::read_dir(&bands).unwrap().count(), 2);
    ask(c, "trash", json!({ "path": bands.parent().unwrap() })).await.unwrap(); // the whole document is yours to bin
}

#[tokio::test]
async fn a_kept_copy_that_is_now_the_same_file_doesnt_count() {
    let Some(c) = in_fixture("a_kept_copy_that_is_now_the_same_file_doesnt_count") else { return };
    let h = home();
    for d in ["Pictures", "Archive"] { fs::create_dir_all(h.join(d)).unwrap(); fs::write(h.join(d).join("p.jpg"), vec![7u8; 3 << 20]).unwrap(); }
    find_dupes(c).await;
    fs::remove_dir_all(h.join("Archive")).unwrap();
    std::os::unix::fs::symlink(h.join("Pictures"), h.join("Archive")).unwrap();
    let r = ask(c, "dupesTrash", json!({ "paths": [h.join("Pictures/p.jpg")] })).await.unwrap();
    assert!(r["moved"] == json!([]) && r["failed"][0]["error"].as_str().unwrap().contains("the last one"), "{r}");
    assert!(h.join("Pictures/p.jpg").exists());
}
