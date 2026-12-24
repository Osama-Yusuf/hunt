// a release opens no console window on Windows
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
fn main() {
    hunt::run();
}
