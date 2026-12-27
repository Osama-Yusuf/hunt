//! The Apps tab on Windows: every program with a window, as Alt+Tab would list it, with the processes
//! that belong to it. Read straight from the window manager, with nothing spawned.
//!
//! Quit is WM_CLOSE to each of its windows, as Task Manager's End task sends, so a program can ask to save.
//! Force quit ends its processes. Windows' desktop and taskbar (explorer.exe) can lose its folder
//! windows but is never ended.
use super::action_body::{decode, ProcessSelection};
use crate::procs::{check_selected, exe_path, signal_selected};
use crate::state::Ctx;
use crate::sys::wide;
use crate::table::{Proc, Table};
use crate::util::{basename, home, round1, ApiErr, ApiResult, Get};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, HWND, LPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP};
use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::UI::Shell::ExtractIconExW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub(crate) use crate::other::identity::me;

/// What doesn't change while a program runs: read once for each start, as an update can replace the file
#[derive(Clone, Default)]
struct Info { name: String, version: String, icon: bool }

#[derive(Default)]
pub struct Apps { last: Mutex<Vec<Value>>, info: Mutex<HashMap<(String, Option<i64>), Info>> }

struct Window { handle: isize, pid: i32, title: String, store: bool }

fn text(f: impl FnOnce(*mut u16, i32) -> i32) -> String {
    let mut b = [0u16; 512];
    let n = f(b.as_mut_ptr(), b.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&b[..n])
}
fn pid_of(w: HWND) -> i32 { let mut pid = 0; unsafe { GetWindowThreadProcessId(w, &mut pid) }; pid as i32 }

/// The windows Alt+Tab shows: visible, with a title, on their own (not a dialog of another window)
fn windows() -> Vec<Window> {
    unsafe extern "system" fn each(w: HWND, out: LPARAM) -> BOOL {
        unsafe { (*(out as *mut Vec<isize>)).push(w as isize) };
        1
    }
    let mut all: Vec<isize> = vec![];
    unsafe { EnumWindows(Some(each), &raw mut all as LPARAM) };
    all.into_iter().filter_map(|handle| {
        let w = handle as HWND;
        if unsafe { IsWindowVisible(w) == 0 || !GetWindow(w, GW_OWNER).is_null() || GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 } { return None; }
        let (title, class) = (text(|b, n| unsafe { GetWindowTextW(w, b, n) }), text(|b, n| unsafe { GetClassNameW(w, b, n) }));
        if title.is_empty() || class == "Progman" || class == "WorkerW" { return None; }
        // a Store app's window belongs to Windows' frame host; the app itself is the window inside it.
        // A cloaked one is suspended out of sight. ponytail: so is one on another virtual desktop, which is missed too
        let store = class == "ApplicationFrameWindow";
        let mut cloaked = 0u32;
        unsafe { DwmGetWindowAttribute(w, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4) };
        if cloaked != 0 && (store || class == "Windows.UI.Core.CoreWindow") { return None; }
        let owner = if store { unsafe { FindWindowExW(w, null_mut(), wide("Windows.UI.Core.CoreWindow").as_ptr(), null()) } } else { w };
        (!owner.is_null()).then(|| Window { handle, pid: pid_of(owner), title, store })
    }).collect()
}

/// The folder a program was installed in, "c:/x/y/"; none for Windows' own, where unrelated programs share one
fn folder(comm: &str) -> Option<String> {
    let c = comm.to_lowercase();
    let root = std::env::var("SystemRoot").unwrap_or_default().replace('\\', "/").to_lowercase() + "/";
    let dir = &c[..c.rfind('/')? + 1];
    (dir.len() > 3 && !dir.starts_with(&root)).then(|| dir.to_string())
}
fn explorer(comm: &str) -> bool { comm.to_lowercase() == format!("{}/explorer.exe", std::env::var("SystemRoot").unwrap_or_default().replace('\\', "/").to_lowercase()) }
/// What a program runs its web pages or its console in: counted with it
fn service(comm: &str) -> bool { ["msedgewebview2.exe", "conhost.exe", "openconsole.exe"].contains(&basename(comm).to_lowercase().as_str()) }

/// The process an app goes by: the first of the same program in a row of starts. A different program with a
/// window is its own app, even in the same folder: Word when Outlook opened it, a game when Steam did
fn main_of(pid: i32, t: &Table) -> i32 {
    let mut at = pid;
    while let Some(up) = t.get(&at).and_then(|p| t.get(&p.ppid)).filter(|up| up.uid == t[&at].uid && folder(&up.comm).is_some() && up.comm.eq_ignore_ascii_case(&t[&at].comm)) { at = up.pid; }
    at
}

/// An app's processes: itself, then what it started. What another app here started is that one's
fn tree<'a>(main: i32, mains: &HashSet<i32>, t: &'a Table) -> Vec<(&'a Proc, bool, bool)> {
    let Some(p) = t.get(&main) else { return vec![] };
    let dir = folder(&p.comm);
    let mut out = vec![(p, true, false)];
    if explorer(&p.comm) { return out; } // it starts whatever is opened from the Start menu
    let mut i = 0;
    while let Some(&(up, up_own, _)) = out.get(i) {
        for k in t.values().filter(|k| k.ppid == up.pid && !mains.contains(&k.pid)) {
            let own = up_own && dir.as_ref().is_some_and(|d| k.comm.to_lowercase().starts_with(d));
            out.push((k, own, !own && service(&k.comm) && (up_own || service(&up.comm))));
        }
        i += 1;
    }
    out[1..].sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(b.0.mem_mb.total_cmp(&a.0.mem_mb)));
    out
}

/// `n` characters of a file's version block. The place and the length come from the file, so neither is trusted
fn words(buf: &[u8], at: usize, n: usize) -> Vec<u16> { buf.get(at..).unwrap_or_default().chunks_exact(2).take(n).map(|b| u16::from_ne_bytes([b[0], b[1]])).collect() }

/// What a program's file says about itself, in the first language it has
fn read_info(path: &str) -> Info {
    let file = wide(path);
    let icon = unsafe { ExtractIconExW(file.as_ptr(), -1, null_mut(), null_mut(), 0) } > 0;
    let mut buf = vec![0u8; unsafe { GetFileVersionInfoSizeW(file.as_ptr(), null_mut()) } as usize];
    if buf.is_empty() || unsafe { GetFileVersionInfoW(file.as_ptr(), 0, buf.len() as u32, buf.as_mut_ptr().cast()) } == 0 { return Info { icon, ..Default::default() }; }
    let ask = |what: &str| {
        let (mut p, mut n) = (null_mut(), 0u32);
        // a string's length is in characters; the language table's, in bytes, is only read as one pair
        if unsafe { VerQueryValueW(buf.as_ptr().cast(), wide(what).as_ptr(), &mut p, &mut n) } == 0 { return vec![]; }
        words(&buf, (p as usize).wrapping_sub(buf.as_ptr() as usize), n as usize)
    };
    let Some(&[lang, page]) = ask(r"\VarFileInfo\Translation").first_chunk::<2>() else { return Info { icon, ..Default::default() } };
    let get = |k: &str| String::from_utf16_lossy(ask(&format!(r"\StringFileInfo\{lang:04x}{page:04x}\{k}")).split(|c| *c == 0).next().unwrap_or_default()).trim().to_string();
    Info { name: get("FileDescription"), version: get("ProductVersion"), icon }
}

fn hunts() -> ApiErr { ApiErr::bad("That's Hunt itself") }
fn desktop() -> ApiErr { ApiErr::bad("That's Windows' desktop and taskbar. Quit closes its folder windows") }

fn runs(pid: i32, started: Option<i64>) -> bool { crate::procs::read(pid).is_some_and(|p| p.started.map(|s| s as i64 * 1000) == started) }
/// Windows won't let Hunt end it. Its owner can't be read then either, so say what it most likely is
fn refused(name: &str) -> ApiErr { ApiErr::new(403, format!("Windows doesn't let Hunt close {name}. It may be running as administrator")) }
fn or_refused(pid: i32, name: &str, e: ApiErr) -> ApiErr {
    let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid as u32) };
    if h.is_null() { return if unsafe { GetLastError() } == ERROR_ACCESS_DENIED { refused(name) } else { e }; }
    unsafe { CloseHandle(h) };
    e
}

/// End them all, whatever happens to one: the rest often exit with the first, and Windows refuses to end
/// one that is already exiting. What counts is what still runs a moment later
async fn end(name: &str, all: &[(i32, Option<i64>)]) -> ApiResult<Value> {
    let failed: Vec<_> = all.iter().map(|&(pid, started)| signal_selected(pid, started, crate::other::libc::SIGKILL).err()).collect();
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let left: Vec<usize> = (0..all.len()).filter(|&i| runs(all[i].0, all[i].1)).collect();
        let Some(&i) = left.first() else { return Ok(json!({})) };
        if Instant::now() > until {
            let why = failed.into_iter().nth(i).flatten().map(|e| or_refused(all[i].0, name, e));
            return Err(match why { Some(e) if left.len() == all.len() => e, why => ApiErr::new(409, format!("{} of {name}'s {} processes still run{}", left.len(), all.len(), why.map(|e| format!(": {}", e.msg)).unwrap_or_default())) });
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

impl Apps {
    fn info(&self, p: &Proc) -> Info {
        let mut known = self.info.lock().unwrap();
        known.entry((p.comm.clone(), p.started_at)).or_insert_with(|| read_info(&p.comm)).clone()
    }

    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        let out = if c.demo {
            let mut all = c.demo_data.get("apps")["apps"].as_array().cloned().unwrap_or_default();
            all.retain(|a| a["kind"] == "app");
            for a in &mut all { a["path"] = Value::Null; a["bundleId"] = Value::Null; }
            all
        } else { tokio::task::block_in_place(|| self.list(c)) };
        *self.last.lock().unwrap() = out.clone();
        Ok(json!({ "apps": out }))
    }

    fn list(&self, c: &Ctx) -> Vec<Value> {
        let (t, ports, home) = (c.table(), c.ports(), home().to_string_lossy().replace('\\', "/").to_lowercase() + "/");
        let front = pid_of(unsafe { GetForegroundWindow() });
        let mut apps: BTreeMap<i32, Vec<Window>> = BTreeMap::new();
        for w in windows() { if t.contains_key(&w.pid) { apps.entry(main_of(w.pid, &t)).or_default().push(w); } }
        let mains: HashSet<i32> = apps.keys().copied().collect();
        self.info.lock().unwrap().retain(|k, _| mains.iter().any(|m| t[m].comm == k.0 && t[m].started_at == k.1));
        apps.iter().map(|(&pid, wins)| {
            let p = &t[&pid];
            let procs = tree(pid, &mains, &t);
            let own: HashSet<String> = procs.iter().filter(|x| x.1).map(|x| x.0.pid.to_string()).collect();
            let sum = |f: fn(&Proc) -> f64| round1(procs.iter().filter(|x| x.1 || x.2).map(|x| f(x.0)).sum());
            let mut ps: Vec<u64> = ports.iter().filter(|x| own.contains(x.str_of("pid"))).filter_map(|x| x["port"].as_u64()).collect();
            ps.sort();
            ps.dedup();
            let info = self.info(p);
            let name = if wins[0].store { wins[0].title.clone() } else if info.name.is_empty() { p.name.clone() } else { info.name };
            json!({
                "name": name, "pid": pid.to_string(), "kind": "app", "startedAt": p.started_at, "launchedAt": p.started_at,
                "path": p.comm.contains('/').then_some(&p.comm), "version": Some(info.version).filter(|v| !v.is_empty()), "hasIcon": info.icon,
                "front": wins.iter().any(|w| w.pid == front), "system": false, "user": p.comm.to_lowercase().starts_with(&home),
                "cpu": sum(|p| p.cpu), "memMB": sum(|p| p.mem_mb), "ports": ps,
                "processes": procs.iter().map(|(p, own, service)| json!({ "pid": p.pid.to_string(), "name": basename(&p.comm), "own": own, "service": service,
                    "cpu": p.cpu, "memMB": p.mem_mb, "startedAt": p.started_at })).collect::<Vec<_>>(),
            })
        }).collect()
    }

    pub fn last(&self) -> Vec<Value> { self.last.lock().unwrap().clone() }

    /// Only apps from the latest scan. The page's list may be older, so look once more before saying it's gone
    async fn find(&self, c: &Ctx, gone: &str, test: impl Fn(&Value) -> bool) -> ApiResult<Value> {
        if let Some(a) = self.last().into_iter().find(&test) { return Ok(a); }
        self.scan(c).await?;
        self.last().into_iter().find(&test).ok_or_else(|| ApiErr::gone(gone))
    }

    pub(super) async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        if !matches!(name, "quit" | "forceQuit" | "kill") { return Err(super::unknown()); }
        let sel: ProcessSelection = decode(p)?;
        let pid = sel.pid()?;
        if me(&pid.to_string()) { return Err(hunts()); }
        // a program can have opened a window since the page's list was made: then it's an app of its own by now
        if name != "kill" { self.scan(c).await?; }
        let has = |a: &Value| a["processes"].as_array().into_iter().flatten().any(|p| p["pid"] == json!(pid.to_string()));
        let a = if name == "kill" { self.find(c, "That process is gone", has).await? } else { self.find(c, "That app is gone", |a| a["pid"] == json!(pid.to_string())).await? };
        let rows: Vec<(i32, Option<i64>, bool)> = a["processes"].as_array().into_iter().flatten()
            .filter_map(|p| Some((p.str_of("pid").parse().ok()?, p["startedAt"].as_i64(), p["own"] == true || p["service"] == true))).collect();
        let started = sel.started.or_else(|| rows.iter().find(|r| r.0 == pid)?.1);
        let app = a.str_of("name");
        check_selected(pid, started).map_err(|e| or_refused(pid, app, e))?;
        if name == "quit" {
            // its own program's processes. What it only started (a server, another app, their consoles) may live on
            let own = a["processes"].as_array().into_iter().flatten().filter(|p| p["own"] == true).filter_map(|p| Some((p.str_of("pid").parse().ok()?, p["startedAt"].as_i64()))).collect::<Vec<_>>();
            return quit(app, (pid, started), &rows, &own).await;
        }
        if exe_path(pid).is_some_and(|p| explorer(&p)) { return Err(desktop()); }
        let mut all = vec![(pid, started)];
        if name == "forceQuit" { all.extend(rows.iter().filter(|r| r.2 && r.0 != pid).map(|r| (r.0, r.1))); }
        end(app, &all).await
    }

    /// PNG of a program's icon, for <img>
    pub async fn icon(&self, _: &Ctx, pid: &str) -> Option<PathBuf> {
        let a = self.last().into_iter().find(|a| a["pid"] == json!(pid) && a["hasIcon"] == true)?;
        png_icon(a["path"].as_str()?).await
    }
}

/// Ask an app's windows to close, and wait for it to end. One that only goes to the tray hasn't quit
async fn quit(name: &str, main: (i32, Option<i64>), rows: &[(i32, Option<i64>, bool)], own: &[(i32, Option<i64>)]) -> ApiResult<Value> {
    let theirs = || windows().into_iter().filter(|w| rows.iter().any(|r| r.2 && r.0 == w.pid && check_selected(r.0, r.1).is_ok())).collect::<Vec<_>>();
    let open = theirs();
    let stays = exe_path(main.0).is_some_and(|p| explorer(&p));
    if open.is_empty() && runs(main.0, main.1) { return Err(ApiErr::new(409, format!("{name} has no open window to close, but is still running. Force quit ends it"))); }
    // a window that waits for an answer is disabled: closing it anyway would throw away what it's asking about
    if open.iter().any(|w| unsafe { IsWindowEnabled(w.handle as HWND) } == 0) { return Err(ApiErr::new(409, format!("{name} is asking something. Answer it first, or force quit"))); }
    for w in &open {
        if unsafe { PostMessageW(w.handle as HWND, WM_CLOSE, 0, 0) } == 0 && unsafe { IsWindow(w.handle as HWND) } != 0 {
            return Err(refused(name));
        }
    }
    // its helpers often end a moment after it
    let helpers = || own.iter().filter(|r| r.0 != main.0 && runs(r.0, r.1)).count();
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if (stays || !runs(main.0, main.1) && helpers() == 0) && theirs().is_empty() { return Ok(json!({})); }
    }
    if !runs(main.0, main.1) && theirs().is_empty() { return Err(ApiErr::new(409, format!("{name} itself has closed. Helper processes of it still running: {}", helpers()))); }
    if theirs().is_empty() { return Err(ApiErr::new(409, format!("{name} closed its windows but is still running"))); }
    Err(ApiErr::new(409, format!("{name} is still open. It may be asking to save")))
}

/// A program's icon as a 64px PNG, made once and kept in the temp folder
pub async fn png_icon(src: &str) -> Option<PathBuf> {
    use sha2::Digest;
    let changed = std::fs::metadata(src).and_then(|m| m.modified()).ok(); // an update can bring another icon
    let hash: String = sha2::Sha256::digest(format!("{src} {changed:?}")).iter().take(8).map(|b| format!("{b:02x}")).collect();
    let out = std::env::temp_dir().join("hunt-icons").join(format!("{hash}.png"));
    if out.exists() { return Some(out); }
    let src = src.to_string();
    tokio::task::spawn_blocking(move || {
        let png = render(&src)?;
        std::fs::create_dir_all(out.parent()?).ok()?;
        crate::util::save_whole(&out, &png).ok()?;
        Some(out)
    }).await.ok()?
}

const SIDE: usize = 64;

fn render(path: &str) -> Option<Vec<u8>> {
    let file = wide(&path.replace('/', "\\"));
    if file.len() > 260 { return None; } // PrivateExtractIcons reads a MAX_PATH buffer
    let mut fixed = [0u16; 260];
    fixed[..file.len()].copy_from_slice(&file);
    let mut icon = null_mut();
    if unsafe { PrivateExtractIconsW(fixed.as_ptr(), 0, SIDE as i32, SIDE as i32, &mut icon, null_mut(), 1, 0) } != 1 || icon.is_null() { return None; }
    let mut parts: ICONINFO = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetIconInfo(icon, &mut parts) } != 0;
    let (color, mask) = (pixels(parts.hbmColor), pixels(parts.hbmMask));
    unsafe { if ok { DeleteObject(parts.hbmColor.cast()); DeleteObject(parts.hbmMask.cast()); } DestroyIcon(icon); }
    let (mut px, mask) = (color?, mask?);
    // an old icon has no alpha of its own: its mask is white where it's see-through
    let flat = px.chunks_exact(4).all(|p| p[3] == 0);
    for (p, m) in px.chunks_exact_mut(4).zip(mask.chunks_exact(4)) { p.swap(0, 2); if flat { p[3] = if m[0] == 0 { 255 } else { 0 }; } }
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, SIDE as u32, SIDE as u32);
    e.set_color(png::ColorType::Rgba);
    e.write_header().ok()?.write_image_data(&px).ok()?;
    Some(out)
}

/// A bitmap's pixels, top row first: blue, green, red, alpha
fn pixels(b: HBITMAP) -> Option<Vec<u8>> {
    if b.is_null() { return None; }
    let mut i: BITMAPINFO = unsafe { std::mem::zeroed() };
    i.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: SIDE as i32, biHeight: -(SIDE as i32), biPlanes: 1, biBitCount: 32, ..unsafe { std::mem::zeroed() } };
    let mut px = vec![0u8; SIDE * SIDE * 4];
    let lines = unsafe {
        let dc = GetDC(null_mut());
        let n = GetDIBits(dc, b, 0, SIDE as u32, px.as_mut_ptr().cast(), &mut i, DIB_RGB_COLORS);
        ReleaseDC(null_mut(), dc);
        n
    };
    (lines == SIDE as i32).then_some(px)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[(i32, i32, &str)]) -> Table {
        rows.iter().map(|&(pid, ppid, comm)| (pid, Proc { pid, ppid, uid: 1, comm: comm.into(), name: basename(comm).into(), nfiles: 1, cpu: 0.0, mem_mb: pid as f64, rss_mb: 0.0,
            disk_r: 0.0, disk_w: 0.0, disk_total: None, cpu_sec: None, started_at: Some(1) })).collect()
    }

    #[test]
    fn processes_go_to_the_app_they_belong_to() {
        let root = std::env::var("SystemRoot").unwrap().replace('\\', "/");
        let (shell, cmd, host) = (format!("{root}/explorer.exe"), format!("{root}/System32/cmd.exe"), format!("{root}/System32/conhost.exe"));
        let t = table(&[
            (10, 0, &shell), (20, 10, "C:/Apps/Steam/steam.exe"), (21, 20, "C:/Apps/Steam/bin/helper.exe"), (22, 21, "C:/apps/Steam/bin/helper.exe"),
            (30, 20, "C:/Games/game.exe"), (31, 30, "C:/Program Files (x86)/Edge/msedgewebview2.exe"), (32, 31, "C:/Program Files (x86)/Edge/msedgewebview2.exe"),
            (40, 10, &cmd), (41, 40, &host), (42, 40, "C:/node/node.exe"), (43, 42, &host), (50, 40, &cmd),
            (60, 0, "C:/Program Files/WSL/wsl.exe"), (61, 60, "C:/Program Files/WSL/wsl.exe"),
            (70, 10, "C:/Office/OUTLOOK.EXE"), (71, 70, "C:/Office/WINWORD.EXE"), (72, 71, "C:/Office/ai.exe"), (73, 70, "C:/Office/ai.exe"), (74, 20, "C:/Apps/Steam/games/x/game.exe"),
        ]);
        let mut t = t;
        t.get_mut(&60).unwrap().uid = 0;
        assert_eq!([22, 30, 40, 50, 10, 61, 71, 74].map(|p| main_of(p, &t)), [21, 30, 40, 50, 10, 61, 71, 74], "a console started from another is its own app, and so is another program in the same folder");
        let of = |main: i32, mains: &[i32]| tree(main, &mains.iter().copied().collect(), &t).iter().map(|(p, own, s)| (p.pid, *own, *s)).collect::<Vec<_>>();
        assert_eq!(of(20, &[10, 20, 30, 74]), [(20, true, false), (22, true, false), (21, true, false)]);
        assert_eq!(of(70, &[70, 71]), [(70, true, false), (73, true, false)], "ending Outlook leaves Word");
        assert_eq!(of(71, &[70, 71]), [(71, true, false), (72, true, false)]);
        assert_eq!(of(30, &[20, 30]), [(30, true, false), (32, false, true), (31, false, true)]);
        assert_eq!(of(40, &[40, 50]), [(40, true, false), (41, false, true), (43, false, false), (42, false, false)]);
        assert_eq!(of(10, &[10]), [(10, true, false)], "the desktop doesn't own what was opened from it");
        assert!(explorer(&shell) && !explorer("C:/x/explorer.exe"));
    }

    /// CI has no lesser account to be refused with, but Windows lets nobody end its System process
    #[test]
    fn a_program_windows_guards_says_why() {
        let why = |pid| or_refused(pid, "Backup", ApiErr::gone("another reason"));
        assert_eq!((why(4).status, why(4).msg), (403, "Windows doesn't let Hunt close Backup. It may be running as administrator".into()));
        let mut child = crate::other::sleeper();
        assert_eq!(why(child.id() as i32).msg, "another reason");
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_version_block_is_never_read_past_its_end() {
        let buf: Vec<u8> = "1.2\0junk".encode_utf16().flat_map(u16::to_ne_bytes).collect();
        let s = |at, n| String::from_utf16(&words(&buf, at, n)).unwrap();
        assert_eq!([s(0, 3), s(0, 999), s(8, 999), s(16, 5), s(17, 5), s(usize::MAX, 5)], ["1.2", "1.2\0junk", "junk", "", "", ""]);
    }

    #[test]
    fn a_program_has_its_name_version_and_icon() {
        let path = format!("{}/System32/notepad.exe", std::env::var("SystemRoot").unwrap().replace('\\', "/"));
        let i = read_info(&path);
        assert_eq!(format!("{}\n{}", i.name, i.version), crate::procs::powershell(&format!("$v = (Get-Item '{path}').VersionInfo; $v.FileDescription.Trim(); $v.ProductVersion.Trim()")));
        assert!(i.icon && !i.name.is_empty());
        let png = render(&path).unwrap();
        let mut r = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
        let mut px = vec![0; r.output_buffer_size().unwrap()];
        r.next_frame(&mut px).unwrap();
        let solid = px.chunks_exact(4).filter(|p| p[3] > 0).count();
        assert!(px.len() == SIDE * SIDE * 4 && solid > 400 && solid < SIDE * SIDE, "{solid} pixels drawn");
        assert!(render("C:/nope.exe").is_none() && !read_info("C:/nope.exe").icon);
    }
}
