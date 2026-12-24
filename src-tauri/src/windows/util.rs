//! util.rs's Windows half: where programs are, and home with forward slashes (see procs.rs).
use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    static H: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    H.get_or_init(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| "C:/".into()).replace('\\', "/"))).clone()
}

pub fn search_path() -> String { std::env::var("PATH").unwrap_or_default() }

pub fn find_bin(name: &str) -> Option<String> {
    std::env::split_paths(&search_path()).flat_map(|d| ["exe", "cmd", "bat"].map(|e| d.join(format!("{name}.{e}")))).find(|p: &PathBuf| Path::is_file(p))
        .map(|p| p.to_string_lossy().into_owned())
}
