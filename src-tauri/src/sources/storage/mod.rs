//! Routes storage actions to scans, maps and cleanup operations.
mod applications;
mod cleanup;
mod compress;
mod findings;
mod hidden;
mod large;
mod map;
mod remove;
mod scan;
mod state;
mod tool;
mod view;
mod volumes;

use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, Get, now_ms, run};
use super::action_body::decode;
use cleanup::freed_log;
pub use findings::{How, Item, docker_size, findings};
pub use remove::safe;
pub(super) use large::is_package;
pub(super) use volumes::mounted_inside;
#[cfg(test)]
pub(super) use volumes::MOUNTED;
use serde_json::{Value, json};
pub use state::Storage;
use std::time::Duration;
pub(crate) use scan::low_now;
pub(crate) use volumes::free_bytes;
pub use volumes::{Device, Mount, browsable, full_disk_access, listed};
use volumes::vol_of;

impl Storage {
    pub(super) fn quiet(name: &str) -> bool {
        matches!(name, "tree" | "large" | "clean" | "look" | "mediaInfo" | "mediaTry" | "mediaDone" | "compressLook" | "compressReveal" | "reveal" | "freed" | "volumes" | "chooseFolder"
            | "trashCheck" | "dupesLook" | "dupesReveal" | "fdaNow" | "appOpen" | "apps")
    }

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        if c.demo && demo_refuses(name) { return Err(ApiErr::bad("Not in the demo")); }
        source_action! { name;
            "scan" | "stop" if c.demo => Ok(json!({})),
            "volumes" if c.demo => Ok(json!({ "list": [] })),
            "chooseFolder" if c.demo => Ok(json!({ "cancelled": true })),
            "chooseFolder" => Self::choose_folder().await,
            "volumes" => { self.vol_map(vol_of(p)); Ok(json!({ "list": self.volumes(false).await })) } // the page is looking at it: keep its map
            "tree" if c.demo && !vol_of(p).is_empty() => {
                let t = crate::demo::get_frozen("storageVolTree");
                if vol_of(p) == t.str_of("path") && matches!(p.str_of("path"), "" | "/") { Ok(t) } else { Err(ApiErr::gone("No demo scan for that disk")) }
            }
            "clean" if c.demo => Ok(json!({ "items": c.demo_data.get("storageClean") })),
            "thinSnapshots" => self.thin_snapshots(c, decode(p)?).await,
            "scan" if !vol_of(p).is_empty() => self.start_volume(p),
            "stop" if !vol_of(p).is_empty() => self.stop_volume(),
            "scan" => self.start(p["quick"] == true),
            "stop" => self.stop_scan(),
            "tree" => self.tree_view(c, p).await,
            "mediaInfo" => self.media_info(c, p.str_of("path")).await,
            "mediaTry" => self.media_try(c, decode(p)?).await,
            "mediaDone" => self.media_done(c, p.str_of("sheet")),
            "compress" => self.compress(c, decode(p)?).await,
            "compressChoose" => self.compress_choose(c, decode(p)?).await,
            "compressLook" => self.compress_look(decode::<crate::sources::action_body::CompressChoice>(p)?.id),
            "compressReveal" => self.compress_reveal(decode::<crate::sources::action_body::CompressChoice>(p)?.id).await,
            "look" => self.look(c, decode(p)?).await,
            "large" => self.large(c, decode(p)?).await,
            "freed" => Ok(freed_log(c, *self.since.get_or_init(now_ms))),
            "clean" => self.clean_list(c).await,
            "run" => self.run_step(c, decode(p)?).await,
            "stopClean" => self.stop_step(decode(p)?),
            "trashCheck" => self.check_trash(c, decode(p)?).await,
            "trash" | "reveal" => self.trash_or_reveal(c, name, decode(p)?).await,
            "apps" => self.apps(c).await,
            // granted Full Disk Access since the list was made? (macOS applies it only after a restart)
            "fdaNow" => Ok(json!({ "fda": full_disk_access() })),
            "appOpen" => self.app_open(c, p).await,
            "uninstall" => self.uninstall(c, decode(p)?).await,
            "dupes" => self.duplicates(c, p).await,
            "dupesReveal" => self.reveal_duplicate(p).await,
            "dupesTrash" => self.trash_dupes(c, decode(p)?).await,
            "dupesLook" => self.preview_duplicates(p),
            "fda" => {
                run("/usr/bin/open", &["x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"], Duration::from_secs(10)).await;
                Ok(json!({}))
            }
        }
    }
}

/// What the demo never does: anything that touches a real path, app, setting or the cleaner
fn demo_refuses(name: &str) -> bool {
    matches!(name, "mediaInfo" | "mediaTry" | "mediaDone" | "compress" | "compressChoose" | "compressLook" | "compressReveal" | "look" | "reveal" | "trash" | "trashCheck" | "run" | "stopClean" | "uninstall" | "appOpen" | "apps" | "fdaNow"
        | "dupes" | "dupesTrash" | "dupesReveal" | "dupesLook" | "fda" | "thinSnapshots")
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod clean_tests;
