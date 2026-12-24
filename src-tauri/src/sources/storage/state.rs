//! Shared state for storage scans, cached listings and concurrent cleanup operations.
use super::findings::Item;
use super::hidden::{Skipped, Snapshots};
use super::tool;
use crate::sources::{dupes, uninstall};
use crate::walk::{Progress, Tree};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// A measurement overlaps an operation if more have started by its end than
// had finished before its first sample. Dropping the guard also covers errors.
#[derive(Default)]
pub(super) struct Operations {
    pub(super) starts: AtomicU64,
    pub(super) finishes: AtomicU64,
}

impl Operations {
    pub(super) fn start(&self) -> FinishOperation<'_> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        FinishOperation(&self.finishes)
    }
}

pub(super) struct FinishOperation<'a>(&'a AtomicU64);
impl Drop for FinishOperation<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub struct Storage {
    pub(super) prog: Arc<Progress>,
    pub(super) scan_stopped: tokio::sync::Notify,
    pub(super) snapshot_lock: tokio::sync::Mutex<()>,
    pub(super) cleans: Operations,
    pub(super) thinnings: Operations,
    pub(super) tools: tool::Tools,
    pub(super) st: Mutex<St>,
    /// the map changed since it was saved (a clean took something off it)
    pub(super) dirty: AtomicBool,
    /// when Hunt started: "this session" in the freed stats
    pub(super) since: std::sync::OnceLock<i64>,
    /// the Apps pane's last listing, and each bundle's size by its mtime
    pub(super) apps: Mutex<(
        Vec<uninstall::App>,
        std::collections::HashMap<String, (i64, u64)>,
    )>,
    /// Duplicates: running, when the last search ended, what it found
    pub(super) dupes: Mutex<(bool, i64, Vec<dupes::Group>)>,
    pub(super) compress: super::compress::Compress,
    pub(super) dprog: Arc<dupes::Prog>,
    /// the low-disk banner went out; quiet until there's room again
    pub(super) low: AtomicBool,
    /// a weekly clean is waiting on its scan
    pub(super) week: AtomicBool,
    /// when the map was last needed: it's let go after a while (it's most of Hunt's memory)
    /// and read back from disk on the next look
    pub(super) used: std::sync::atomic::AtomicI64,
    /// trashes and cleans under way: the map stays while they take things off it
    pub(super) holds: std::sync::atomic::AtomicUsize,
    /// an automatic check is still running (a clean command can take minutes)
    pub(super) auto_busy: AtomicBool,
    /// the volume list is being read in the background
    pub(super) parts_busy: AtomicBool,
    /// another mounted disk's map: in memory only, one disk at a time
    pub(super) vol: Mutex<VolScan>,
    pub(super) vprog: Arc<Progress>,
    /// onboarding's quick look: running, what it found so far (it counts up), and the one look
    /// that may write here: a newer one stops the old, whose late results go nowhere
    pub(super) quick: Mutex<Quick>,
    /// the mounted disks, listed at most every 30s
    /// and the listing in flight: one at a time, so a hung network mount ties up one thread, not one per ask
    pub(super) vols: tokio::sync::Mutex<(
        Option<(i64, Vec<Value>)>,
        Option<tokio::sync::watch::Receiver<Option<Vec<Value>>>>,
    )>,
}

#[derive(Default)]
pub(super) struct VolScan {
    pub(super) path: String,
    pub(super) mount: String,
    pub(super) gone: String,
    pub(super) skipped: usize,
    pub(super) running: bool,
    pub(super) walking: bool,
    pub(super) started: i64,
    pub(super) took: i64,
    pub(super) at: i64,
    pub(super) tree: Option<Arc<Tree>>,
    pub(super) used: i64,
}

#[derive(Default)]
pub(super) struct St {
    pub(super) running: bool,
    pub(super) started: i64,
    pub(super) took: i64,
    pub(super) at: i64,
    pub(super) tree: Option<Arc<Tree>>,
    pub(super) items: Vec<Item>,
    pub(super) snapshots: Snapshots,
    pub(super) skipped: Option<Skipped>,
    /// the whole scan's size, kept while the map itself is let go
    pub(super) scanned: Option<u64>,
    pub(super) disk: Option<(i64, Value)>,
    /// what makes up macOS and swap, read once per scan
    pub(super) parts: Option<(i64, Value)>,
    pub(super) restored: bool,
}

/// Onboarding's quick look (Storage::quick_look)
#[derive(Default)]
pub(super) struct Quick {
    pub(super) running: bool,
    pub(super) found: u64,
    pub(super) prog: Arc<Progress>,
}
