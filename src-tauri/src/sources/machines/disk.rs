//! What fills a machine's disk: one `du` over your own SSH login, like the list of its sessions.
//! The agent can't do this: it runs without rights to /home, /root or Docker's folder, which is where
//! the space goes. Read only. One scan at a time, and only the last one is kept.
use super::{bad, find, load, now_ms, secs, sq, ssh, ssh_config, ssh_error, ssh_target, ApiResult, Ctx, Get, Machines};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

/// $1 the mount, $2 the smallest size worth a line, in KB. Lines out, tab after each letter:
/// P the folder du walks, R when it reads as root, N lines so far, D/F size and path of a folder or a file,
/// E how many things it couldn't read. du names a folder right after what is in it, which tells the two apart.
const SCRIPT: &str = r#"export LC_ALL=C
p=$1; s=
if [ "$(uname)" = Darwin ] && [ "$p" = / ] && [ -d /System/Volumes/Data ]; then p=/System/Volumes/Data; fi
if [ "$(id -u)" = 0 ]; then echo "R	1"; elif command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then s="sudo -n"; echo "R	1"; fi
n="nice -n 19"; if ionice -c3 true 2>/dev/null; then n="$n ionice -c3"; fi
echo "P	$p"
exec 4>&1
{ $s $n du -xak "$p" 2>&1 >&3 3>&- 4>&- | awk 'END { print "E\t" NR }' >&4; } 3>&1 | awk -v min="$2" '
{ i = index($0, "\t"); k = substr($0, 1, i - 1); if (k !~ /^[0-9]+$/) next
  f = substr($0, i + 1); n++
  if (k + 0 >= min) { q = f; if (q !~ /\/$/) q = q "/"; print (index(prev, q) == 1 ? "D" : "F") "\t" k "\t" f }
  prev = f; if (n % 5000 == 0) { print "N\t" n; fflush() } }
END { print "N\t" n }'"#;
/// More lines than the smallest size allows for means something is off
const MOST: usize = 200_000;
/// Folders deeper than this count into the one above
const DEEP: usize = 64;

/// What the demo's servers hold: thousandths of the space in use, folders after what is in them
const DEMO: &str = "F 118 /var/lib/docker/overlay2/media-server
F 84 /var/lib/docker/overlay2/web
F 41 /var/lib/docker/overlay2/postgres
D 268 /var/lib/docker/overlay2
F 72 /var/lib/docker/volumes/pgdata
F 38 /var/lib/docker/volumes/uploads
D 116 /var/lib/docker/volumes
D 390 /var/lib/docker
D 402 /var/lib
D 58 /var/log/journal
F 21 /var/log/nginx/access.log
D 24 /var/log/nginx
D 88 /var/log
D 34 /var/cache/apt/archives
D 40 /var/cache/apt
D 46 /var/cache
D 540 /var
F 96 /srv/backups/weekly-52.tar.zst
F 88 /srv/backups/weekly-51.tar.zst
D 190 /srv/backups
D 212 /srv
D 74 /home/deploy/app/node_modules
D 92 /home/deploy/app
D 104 /home/deploy
D 108 /home
D 62 /usr/lib
D 24 /usr/share
D 104 /usr
F 28 /swapfile
D 1000 /";

#[derive(Default)]
pub(super) struct Scan { id: String, mount: String, started: i64, files: AtomicU64, done: Mutex<Option<Value>> }
pub(super) struct Kept(Arc<Scan>, tokio::task::JoinHandle<()>);
impl Drop for Kept { fn drop(&mut self) { self.1.abort(); } } // ends ssh too: kill_on_drop

/// du's lines, folded into folders inside folders
#[derive(Default)]
struct Fold { root: String, sudo: bool, denied: u64, lines: usize, open: Vec<(String, Value)>, top: Option<Value> }
impl Fold {
    /// Err when the answer is too long; Ok(Some) for a new count of what was read
    fn line(&mut self, l: &str) -> Result<Option<u64>, ()> {
        let Some((kind, rest)) = l.split_once('\t') else { return Ok(None) };
        match kind {
            "P" => self.root = rest.into(),
            "R" => self.sudo = true,
            "E" => self.denied = rest.trim().parse().unwrap_or(0),
            "N" => return Ok(rest.trim().parse().ok()),
            "D" | "F" => {
                self.lines += 1;
                if self.lines > MOST { return Err(()); }
                let Some((kb, path)) = rest.split_once('\t') else { return Ok(None) };
                let size = kb.parse::<u64>().unwrap_or(0).saturating_mul(1024);
                let whole = path.trim_end_matches('/') == self.root.trim_end_matches('/');
                // some du write //etc for the root's own folders
                let path = path.replace("//", "/");
                if !whole && path.matches('/').count() > DEEP { return Ok(None); }
                let inside = format!("{}/", path.trim_end_matches('/'));
                let at = self.open.iter().rposition(|(p, _)| !p.starts_with(&inside)).map_or(0, |i| i + 1);
                let mut kids: Vec<Value> = self.open.drain(at..).map(|(p, mut v)| { v["n"] = json!(p[inside.len()..]); v }).collect();
                kids.sort_by_key(|k| std::cmp::Reverse(k["s"].as_u64()));
                let rest = size.saturating_sub(kids.iter().filter_map(|k| k["s"].as_u64()).sum());
                let mut v = json!({ "s": size });
                if kind == "D" { v["d"] = json!(1); }
                if !kids.is_empty() {
                    if rest > 0 { kids.push(json!({ "n": "Smaller items", "s": rest, "rest": 1 })); }
                    v["kids"] = json!(kids);
                }
                if whole { self.top = Some(v); } else { self.open.push((path, v)); }
            }
            _ => {}
        }
        Ok(None)
    }
}

fn command(mount: &str, used: f64) -> String {
    // at most 4,000 separate items on a disk, whatever it holds, and none under 1 MB
    let min = ((used / 4000.0 / 1024.0) as u64).max(1024);
    format!("sh -c {} hunt {} {min}", sq(SCRIPT), sq(mount))
}

async fn scan(target: String, cmd: String, s: &Scan) -> Value {
    let fail = |e: String| json!({ "error": e });
    let mut c = tokio::process::Command::new(ssh());
    #[cfg(target_os = "linux")]
    crate::desktop::clean(c.as_std_mut());
    #[cfg(windows)]
    c.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    c.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15", "--", &target, &cmd]).env("PATH", crate::util::search_path())
        .kill_on_drop(true).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = match c.spawn() { Ok(c) => c, Err(e) => return fail(e.to_string()) };
    let (mut out, err) = (BufReader::new(child.stdout.take().unwrap()), child.stderr.take().unwrap());
    let said = tokio::spawn(async move { let mut b = vec![]; let _ = err.take(16_384).read_to_end(&mut b).await; String::from_utf8_lossy(&b).into_owned() });
    let (mut fold, mut buf) = (Fold::default(), vec![]);
    loop {
        buf.clear();
        // a file's name is any bytes, and as long as its folder lets it be
        match (&mut out).take(65_536).read_until(b'\n', &mut buf).await { Ok(0) | Err(_) => break, Ok(_) => {} }
        match fold.line(String::from_utf8_lossy(&buf).trim_end_matches('\n')) {
            Ok(Some(n)) => s.files.store(n, Relaxed),
            Ok(None) => {}
            Err(()) => return fail("This disk has too much to list".into()),
        }
    }
    let code = child.wait().await.ok().and_then(|c| c.code()).unwrap_or(-1);
    let said = said.await.unwrap_or_default();
    if code == 255 { return fail(ssh_error(&said)); }
    let Some(mut tree) = fold.top else {
        return fail(said.trim().lines().last().map(|l| l.chars().take(200).collect()).filter(|l: &String| !l.is_empty()).unwrap_or_else(|| "The machine couldn't read this disk".into()));
    };
    tree["n"] = json!(s.mount);
    json!({ "tree": tree, "root": fold.sudo, "denied": fold.denied, "at": now_ms() })
}

impl Machines {
    /// {id, mount}: starts reading that disk, in place of any other scan
    pub(super) fn disk_scan(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        if c.demo { return self.demo_scan(c, p); }
        let mut list = load(&c.data);
        let m = find(&mut list, p.str_of("id"))?;
        let (id, mount) = (p.str_of("id"), p.str_of("mount"));
        // only a disk the machine itself named
        let used = self.live.lock().unwrap().get(id).and_then(|l| l.snap.as_ref()).and_then(|s| s["disks"].as_array())
            .and_then(|d| d.iter().find(|d| d["mount"] == mount)).map(|d| d["used"].as_f64().unwrap_or(0.0)).ok_or_else(|| bad("This machine doesn't have that disk"))?;
        if !mount.starts_with('/') { return Err(bad("Hunt can't read this kind of disk")); }
        let (target, cmd) = (ssh_target(m, ssh_config), command(mount, used));
        let s = Arc::new(Scan { id: id.into(), mount: mount.into(), started: now_ms(), ..Default::default() });
        let mine = s.clone();
        let task = tokio::spawn(async move {
            let r = tokio::time::timeout(secs(3600), scan(target, cmd, &mine)).await.unwrap_or_else(|_| json!({ "error": "Stopped after an hour" }));
            *mine.done.lock().unwrap() = Some(r);
        });
        *self.disk.lock().unwrap() = Some(Kept(s, task));
        Ok(json!({}))
    }

    /// A made-up server's disk, in proportion to what the demo says is used on it
    fn demo_scan(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let (id, mount) = (p.str_of("id"), p.str_of("mount"));
        let d = c.demo_data.get("machines");
        let used = d["machines"].as_array().and_then(|a| a.iter().find(|m| m["id"] == id)).and_then(|m| m["snap"]["disks"].as_array())
            .and_then(|a| a.iter().find(|d| d["mount"] == mount)).and_then(|d| d["used"].as_f64()).ok_or_else(|| bad("This machine doesn't have that disk"))?;
        let mut f = Fold { root: "/".into(), ..Default::default() };
        for l in DEMO.lines() {
            let (kind, rest) = l.split_once(' ').unwrap();
            let (share, path) = rest.split_once(' ').unwrap();
            let _ = f.line(&format!("{kind}\t{}\t{path}", (used / 1024.0 / 1000.0 * share.parse::<f64>().unwrap()) as u64));
        }
        let mut tree = f.top.unwrap();
        tree["n"] = json!(mount);
        let s = Scan { id: id.into(), mount: mount.into(), started: now_ms(), files: AtomicU64::new(412_806), done: Mutex::new(Some(json!({ "tree": tree, "root": true, "denied": 0, "at": now_ms() }))) };
        *self.disk.lock().unwrap() = Some(Kept(Arc::new(s), tokio::spawn(async {})));
        Ok(json!({}))
    }

    /// {id, has}: how the scan of this machine goes, with what it found unless the page has it already
    pub(super) fn disk(&self, p: &Value) -> Value {
        let kept = self.disk.lock().unwrap();
        let Some(s) = kept.as_ref().map(|k| &k.0).filter(|s| s.id == p.str_of("id")) else { return json!({}) };
        let done = s.done.lock().unwrap();
        let mut v = json!({ "mount": s.mount, "started": s.started, "files": s.files.load(Relaxed), "running": done.is_none() });
        if let Some(Value::Object(d)) = done.as_ref() {
            for (k, x) in d { if k != "tree" || p["has"] != json!(s.started) { v[k] = x.clone(); } }
        }
        v
    }

    pub(super) fn disk_stop(&self, p: &Value) -> Value {
        self.disk.lock().unwrap().take_if(|k| k.0.id == p.str_of("id") && k.0.done.lock().unwrap().is_none());
        json!({})
    }

    /// One of these, in your own terminal over SSH: sudo asks for the password there. Nothing the page sends is run
    pub(super) fn disk_clean(what: &str) -> ApiResult<String> {
        let cmd = match what {
            "apt" => "apt-get clean", "dnf" => "dnf clean packages", "yum" => "yum clean packages", "pacman" => "pacman -Sc",
            "apk" => "apk cache clean", "journal" => "journalctl --vacuum-size=200M", _ => return Err(bad("Unknown cleanup")),
        };
        Ok(format!("sh -c {}", sq(&format!("if [ \"$(id -u)\" = 0 ]; then set --; elif command -v sudo >/dev/null; then set -- sudo; else set -- doas; fi; echo \"$ $* {cmd}\"; exec \"$@\" {cmd}"))))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn fold(lines: &str) -> Fold { let mut f = Fold::default(); for l in lines.lines() { f.line(l).unwrap(); } f }

    #[test]
    fn lines_become_folders() {
        let f = fold("R\t1\nP\t/\nN\t20000\nF\t300\t//var/log/big one.log\nD\t400\t//var/log\nD\t500\t//var\nF\t900\t//swap\nD\t2000\t/\nE\t3");
        assert!(f.sudo && f.denied == 3 && f.open.is_empty());
        let t = f.top.unwrap();
        assert_eq!(t["s"], 2000 * 1024);
        assert_eq!(t["kids"].as_array().unwrap().iter().map(|k| (k["n"].as_str().unwrap(), k["s"].as_u64().unwrap() / 1024)).collect::<Vec<_>>(), [("swap", 900), ("var", 500), ("Smaller items", 600)]);
        assert_eq!(t["kids"][1]["kids"][0]["kids"][0], json!({ "n": "big one.log", "s": 300 * 1024 }));
        assert!(t["kids"][0]["d"].is_null() && t["kids"][1]["d"] == 1);
    }

    #[test]
    fn neighbours_with_the_same_start_stay_apart() {
        let t = fold("P\t/d\nF\t2\t/d/a/x\nD\t3\t/d/a\nF\t5\t/d/ab\nnoise\nD\tzz\nD\t9\t/d").top.unwrap();
        assert_eq!(t["kids"].as_array().unwrap().len(), 3, "{t}");
        assert_eq!(t["kids"][0]["n"], "ab");
        let deep = format!("P\t/\nF\t5\t{}\nD\t9\t/", "/x".repeat(500));
        assert!(fold(&deep).top.unwrap()["kids"].is_null());
        let mut f = Fold { lines: MOST, ..Default::default() };
        assert!(f.line("F\t1\t/a").is_err());
    }

    /// The script itself, with this computer's own du and awk
    #[test]
    fn the_script_reads_a_folder() {
        let d = std::env::temp_dir().canonicalize().unwrap().join(format!("hunt-du-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let odd = d.join("it's $(touch no)").join("in side");
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join("big\ttab"), vec![1u8; 3 << 20]).unwrap();
        std::fs::write(d.join("small"), "x").unwrap();
        let o = std::process::Command::new("sh").args(["-c", &command(d.to_str().unwrap(), 0.0)]).output().unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        let f = fold(&out);
        let t = f.top.unwrap_or_else(|| panic!("{out} {}", String::from_utf8_lossy(&o.stderr)));
        assert_eq!((f.denied, &t["kids"][0]["n"], &t["kids"][0]["d"]), (0, &json!("it's $(touch no)"), &json!(1)), "{t}");
        let file = &t["kids"][0]["kids"][0]["kids"][0];
        assert!(file["n"] == "big\ttab" && file["d"].is_null() && file["s"].as_u64().unwrap() >= 3 << 20, "{t}");
        assert!(out.lines().any(|l| l.starts_with("N\t")));
    }

    /// The demo's folders add up, so its map has no holes
    #[test]
    fn the_demo_adds_up() {
        let f = fold(&format!("P\t/\n{}", DEMO.lines().map(|l| l.replacen(' ', "\t", 2)).collect::<Vec<_>>().join("\n")));
        fn check(v: &Value) {
            let kids = v["kids"].as_array().cloned().unwrap_or_default();
            assert!(kids.is_empty() || kids.iter().map(|k| k["s"].as_u64().unwrap()).sum::<u64>() == v["s"].as_u64().unwrap(), "{v}");
            kids.iter().for_each(check);
        }
        assert!(f.open.is_empty());
        check(&f.top.unwrap());
    }

    #[test]
    fn cleanups_come_from_a_list() {
        assert!(Machines::disk_clean("journal").unwrap().contains("journalctl --vacuum-size=200M"));
        assert!(Machines::disk_clean("apt; reboot").is_err() && Machines::disk_clean("").is_err());
    }
}
