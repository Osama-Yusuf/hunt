//! Terminals inside Hunt: the source's command (tmux attach, ssh, docker exec...) runs in a
//! real pty, rendered by xterm.js in the page, so prefix keys, copy mode and mouse behave like Terminal.
use crate::state::Ctx;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::UnboundedSender;

/// Set by multiplexers: Hunt started inside one would make the attach refuse to nest
const NESTING_VARS: &[&str] = &["TMUX", "TMUX_PANE", "ZELLIJ", "ZELLIJ_SESSION_NAME", "STY", "HERDR_SESSION", "HERDR_SOCKET_PATH"];

pub struct Term {
    master: Box<dyn MasterPty + Send>,
    /// what's typed, for a thread of its own: a program that isn't reading blocks the write, not the page
    writer: std::sync::mpsc::Sender<Vec<u8>>,
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
    /// false once the page closed it, so its exit isn't reported
    open: Arc<AtomicBool>,
}

impl Term {
    pub fn write(&self, data: &str) { let _ = self.writer.send(data.into()); }
    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.master.resize(PtySize { cols: cols.max(20), rows: rows.max(5), pixel_width: 0, pixel_height: 0 });
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        self.open.store(false, Ordering::SeqCst);
        let _ = self.child.lock().unwrap().kill();
    }
}

fn queue(mut to: Box<dyn Write + Send>) -> std::sync::mpsc::Sender<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || for data in rx { if to.write_all(&data).is_err() { break; } });
    tx
}

/// Bytes to text across reads: a character split between two reads waits for its other half
#[derive(Default)]
pub struct Utf8Stream { rest: Vec<u8> }
impl Utf8Stream {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.rest.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.rest) {
                Ok(s) => { out.push_str(s); self.rest.clear(); return out; }
                Err(e) => {
                    let good = e.valid_up_to();
                    out.push_str(std::str::from_utf8(&self.rest[..good]).unwrap());
                    match e.error_len() {
                        None => { self.rest.drain(..good); return out; } // cut at the end: keep it for the next read
                        Some(n) => { out.push('\u{FFFD}'); self.rest.drain(..good + n); }
                    }
                }
            }
        }
    }
}

const BLOCKED: &str = "\r\n\x1b[33mmacOS kept Hunt off your local network. Turn on Hunt in System Settings > Privacy & Security > Local Network, then try again.\x1b[0m\r\n";

fn send(out: &UnboundedSender<String>, generation: Option<u64>, mut msg: Value) {
    if let Some(g) = generation { msg["gen"] = json!(g); }
    let _ = out.send(msg.to_string());
}

/// Open the source's terminal for this page; messages go out through `out`
pub async fn open(c: &Ctx, m: &Value, out: UnboundedSender<String>) -> Option<Term> {
    let generation = m["gen"].as_u64();
    let params = m.get("params").cloned().unwrap_or(json!({}));
    let spec = if c.demo { Ok(c.demo_data.terminal(m["source"].as_str().unwrap_or(""), &params)) } else { c.sources.terminal(c, m["source"].as_str().unwrap_or(""), &params).await };
    let spec = match spec {
        Ok(Some(s)) => s,
        Ok(None) => { send(&out, generation, json!({ "type": "term-exit", "reason": "This session is gone" })); return None; }
        Err(e) => { send(&out, generation, json!({ "type": "term-exit", "reason": e.msg })); return None; }
    };
    let size = PtySize { cols: m["cols"].as_u64().unwrap_or(80).max(20) as u16, rows: m["rows"].as_u64().unwrap_or(24).max(5) as u16, pixel_width: 0, pixel_height: 0 };
    let started = native_pty_system().openpty(size).map_err(|e| e.to_string()).and_then(|pair| {
        let mut cmd = CommandBuilder::new(&spec.file);
        cmd.args(&spec.args);
        cmd.cwd(spec.cwd.clone().map(std::path::PathBuf::from).unwrap_or_else(crate::util::home));
        for k in NESTING_VARS { cmd.env_remove(k); }
        #[cfg(target_os = "linux")]
        for (k, v) in crate::desktop::outside() { match v { Some(v) => cmd.env(k, v), None => cmd.env_remove(k) } }
        cmd.env("TERM", "xterm-256color");
        cmd.env("PATH", crate::util::search_path());
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        Ok((pair.master, child, reader, writer))
    });
    let (master, child, mut reader, writer) = match started {
        Ok(x) => x,
        Err(e) => { send(&out, generation, json!({ "type": "term-exit", "reason": format!("Could not start: {e}") })); return None; }
    };
    let term = Term { master, writer: queue(writer), child: Arc::new(Mutex::new(child)), open: Arc::new(AtomicBool::new(true)) };

    // typed in, so it never shows in a command line; input_when waits until the far side is ready
    let mut input = spec.input.clone();
    if spec.input_when.is_none() { if let Some(i) = input.take() { term.write(&i); } }
    let _ = out.send(json!({ "type": "term-start" }).to_string());

    let (writer, child, open) = (term.writer.clone(), term.child.clone(), term.open.clone());
    let (when, keep) = (spec.input_when.clone(), spec.keep);
    let demo_machine = c.demo.then(|| params["id"].clone());
    // Windows leaves the pty open when its program ends, so the read below never does: someone else has to see it go
    #[cfg(windows)]
    {
        let (child, open, out) = (child.clone(), open.clone(), out.clone());
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if !open.load(Ordering::SeqCst) { return; }
            let code = match child.lock().unwrap().try_wait() { Ok(None) => continue, Ok(Some(s)) => s.exit_code(), Err(_) => 1 };
            std::thread::sleep(std::time::Duration::from_millis(300)); // its last words are still on their way
            if open.swap(false, Ordering::SeqCst) { send(&out, generation, json!({ "type": "term-exit", "reason": if keep || code != 0 { "Ended" } else { "Detached" }, "code": code })); }
            return;
        });
    }
    std::thread::spawn(move || {
        let mut buf = [0u8; 16384];
        let mut utf8 = Utf8Stream::default();
        let mut blocked = false;
        loop {
            let n = match reader.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => n };
            let mut data = utf8.push(&buf[..n]);
            // macOS's Local Network privacy shows up in ssh as this odd error
            if !blocked && data.contains("connect to host") && data.contains("Undefined error: 0") { blocked = true; data.push_str(BLOCKED); }
            if when.as_deref().is_some_and(|w| data.contains(w)) {
                if let Some(i) = input.take() { let _ = writer.send(i.into_bytes()); }
            }
            if cfg!(windows) && !open.load(Ordering::SeqCst) { continue; } // closing a pty waits until all it wrote is read
            if !open.load(Ordering::SeqCst) { return; }
            send(&out, generation, json!({ "type": "term-out", "data": data }));
        }
        if cfg!(windows) { return; }
        // a one-shot command (an install) or a failure keeps its output on screen; a detach just closes
        // never block holding the child: closing the page kills it through the same lock
        let mut code = 1;
        for _ in 0..100 {
            match child.lock().unwrap().try_wait() { Ok(Some(s)) => { code = s.exit_code(); break; } Ok(None) => {}, Err(_) => break }
            if !open.load(Ordering::SeqCst) { break; }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if let Some(id) = demo_machine.filter(|_| code == 0) { crate::state::ctx().demo_data.agent_updated(&id); }
        if open.load(Ordering::SeqCst) {
            let reason = if keep || code != 0 { "Ended" } else { "Detached" };
            send(&out, generation, json!({ "type": "term-exit", "reason": reason, "code": code }));
        }
    });
    Some(term)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queued_messages_keep_the_generation_of_their_terminal() {
        let (out, mut q) = tokio::sync::mpsc::unbounded_channel();
        let data = json!({ "type": "term-out", "data": "hello" });
        let exit = json!({ "type": "term-exit", "reason": "Detached", "code": 0 });
        send(&out, Some(2), data.clone());
        send(&out, Some(1), exit.clone());
        send(&out, None, data.clone());
        for (mut expected, generation) in [(data.clone(), Some(2)), (exit, Some(1)), (data, None)] {
            if let Some(g) = generation { expected["gen"] = json!(g); }
            assert_eq!(q.try_recv().unwrap(), expected.to_string());
        }
    }

    #[cfg(unix)] // it needs /bin/sleep
    #[test]
    fn a_program_that_reads_nothing_holds_up_neither_typing_nor_closing() {
        use std::time::{Duration, Instant};
        let pair = native_pty_system().openpty(PtySize::default()).unwrap();
        let mut cmd = CommandBuilder::new("/bin/sleep");
        cmd.arg("20");
        let child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        std::thread::spawn(move || while matches!(reader.read(&mut [0; 4096]), Ok(n) if n > 0) {});
        let writer = queue(pair.master.take_writer().unwrap());
        let term = Term { master: pair.master, writer, child: Arc::new(Mutex::new(child)), open: Arc::new(AtomicBool::new(true)) };
        let (at, child) = (Instant::now(), term.child.clone());
        for _ in 0..50 { term.write(&"pasted line\n".repeat(400)); }
        drop(term);
        assert!(at.elapsed() < Duration::from_secs(5), "{:?}", at.elapsed());
        while child.lock().unwrap().try_wait().unwrap().is_none() { assert!(at.elapsed() < Duration::from_secs(10)); std::thread::sleep(Duration::from_millis(20)); }
    }

    #[test]
    fn typing_arrives_whole_and_in_order() {
        let got = Arc::new(Mutex::new(vec![]));
        struct Slow(Arc<Mutex<Vec<u8>>>);
        impl Write for Slow {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { std::thread::yield_now(); let n = b.len().min(3); self.0.lock().unwrap().extend(&b[..n]); Ok(n) }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        let tx = queue(Box::new(Slow(got.clone())));
        let want: String = (0..200).map(|i| format!("line {i}\n")).collect();
        for l in want.split_inclusive('\n') { tx.send(l.into()).unwrap(); }
        drop(tx);
        for _ in 0..500 { if got.lock().unwrap().len() >= want.len() { break; } std::thread::sleep(std::time::Duration::from_millis(10)); }
        assert_eq!(String::from_utf8(got.lock().unwrap().clone()).unwrap(), want);
    }

    #[test]
    fn split_characters_wait_for_their_other_half() {
        let mut s = Utf8Stream::default();
        let bytes = "→ok".as_bytes(); // → is 3 bytes
        assert_eq!(s.push(&bytes[..2]), "");
        assert_eq!(s.push(&bytes[2..]), "→ok");
        assert_eq!(s.push(&[0xff, b'a']), "\u{FFFD}a");
    }
}
