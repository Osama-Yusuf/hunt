// until every tab is on every system, some shared code has no caller there
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[cfg_attr(not(target_os = "macos"), path = "other/migration.rs")]
mod migration;
#[cfg_attr(not(target_os = "macos"), path = "other/app.rs")]
pub mod app;
#[cfg(target_os = "macos")]
pub mod alerts;
pub mod auth;
pub mod demo;
#[cfg(target_os = "linux")]
#[path = "linux/desktop.rs"]
mod desktop;
pub mod detect;
#[cfg_attr(target_os = "linux", path = "linux/fds.rs")]
#[cfg_attr(windows, path = "windows/fds.rs")]
pub mod fds;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg_attr(not(target_os = "macos"), path = "other/orb.rs")]
pub mod orb;
#[cfg(not(target_os = "macos"))]
mod other;
pub mod phone;
pub mod ports;
#[cfg_attr(target_os = "linux", path = "linux/procs.rs")]
#[cfg_attr(windows, path = "windows/procs.rs")]
pub mod procs;
#[cfg(target_os = "macos")]
pub mod runner;
pub mod server;
pub mod settings;
pub mod sources;
pub mod state;
#[cfg_attr(target_os = "linux", path = "linux/sys.rs")]
#[cfg_attr(windows, path = "windows/sys.rs")]
pub mod sys;
pub mod table;
pub mod term;
pub mod top;
#[cfg(windows)]
#[path = "windows/tray.rs"]
mod tray;
pub mod usage;
#[cfg_attr(not(any(target_os = "macos", windows)), path = "other/walk.rs")]
pub mod walk;
pub mod update;
pub mod util;

pub use app::run;
