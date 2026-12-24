//! What Linux and Windows share. The Mac build compiles nothing in here.
//! Per-system code is in ../linux and ../windows.
pub mod identity;
pub mod libc;
pub mod listener;
pub mod page;
pub mod route;

/// A child that does nothing for a minute
#[cfg(test)]
pub(crate) fn sleeper() -> std::process::Child {
    use std::process::{Command, Stdio};
    let mut c = if cfg!(windows) { let mut c = Command::new("ping"); c.args(["-n", "60", "127.0.0.1"]); c } else { let mut c = Command::new("sleep"); c.arg("60"); c };
    let child = c.stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300)); // past exec
    child
}
