//! Linux and Windows: Hunt says when a newer version is out and links to it. It downloads and installs nothing:
//! a .deb needs the administrator, and there's no signature of ours on these packages yet.
//! It reads a file of their own in the latest release, so one that has only the Mac's app offers nothing here.
use crate::state::ctx;
use crate::util::{now_ms, ApiErr, ApiResult};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;

const RELEASES: &str = "https://github.com/Osama-Yusuf/hunt/releases";

struct Status { state: &'static str, latest: Option<String>, error: Option<String>, checked: Option<i64> }
static STATUS: Mutex<Status> = Mutex::new(Status { state: "idle", latest: None, error: None, checked: None });

/// "1.9.35" as numbers. Anything else isn't a version of ours, and never reaches the link
fn version(s: &str) -> Option<[u32; 3]> {
    let v: Vec<u32> = s.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    v.try_into().ok()
}

fn newer(theirs: &str, ours: &str) -> Option<String> {
    let v = version(theirs)?;
    (v > version(ours)?).then(|| v.map(|n| n.to_string()).join("."))
}

/// What /api/update answers and what's pushed to the page as { type: 'update' }
pub fn payload() -> Value {
    let (s, cur) = (STATUS.lock().unwrap(), &ctx().version);
    json!({
        "current": cur, "latest": s.latest.as_ref().unwrap_or(cur), "available": s.latest.is_some(), "state": s.state,
        "error": s.error, "checkedAt": s.checked, "canInstall": false,
        "url": s.latest.as_ref().map_or(format!("{RELEASES}/latest"), |v| format!("{RELEASES}/tag/v{v}")),
    })
}

async fn latest() -> Result<Option<String>, reqwest::Error> {
    let url = crate::migration::var("HUNT_UPDATE_URL").unwrap_or_else(|_| format!("{RELEASES}/latest/download/latest-desktop.json"));
    let r = ctx().http.get(url).send().await?;
    if r.status() == 404 { return Ok(None); }
    Ok(newer(r.error_for_status()?.json::<Value>().await?["version"].as_str().unwrap_or(""), &ctx().version))
}

pub async fn check() -> ApiResult<Value> {
    if ctx().demo { return Ok(payload()); }
    let found = latest().await;
    {
        let mut s = STATUS.lock().unwrap();
        s.checked = Some(now_ms());
        match found {
            Ok(v) => { (s.state, s.latest, s.error) = ("idle", v, None); }
            Err(e) => { (s.state, s.error) = ("error", Some(format!("Couldn't check for updates: {}", e.without_url()))); }
        }
    }
    let mut p = payload();
    p["type"] = json!("update");
    ctx().hub.send(p.to_string());
    Ok(payload())
}

pub async fn install() -> ApiResult<Value> { Err(ApiErr::new(503, "Download the new version from its page")) }
pub fn relaunch() -> ApiResult<Value> { Err(ApiErr::new(503, "Quit Hunt and open it again")) }

/// A minute after launch, then every 6 hours
pub fn start() {
    tauri::async_runtime::spawn(async {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            let _ = check().await;
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::newer;
    #[test]
    fn only_a_newer_version_of_ours_is_offered() {
        assert_eq!(newer("1.9.35", "1.9.34").as_deref(), Some("1.9.35"));
        assert_eq!(newer("1.10.0", "1.9.34").as_deref(), Some("1.10.0"));
        for no in ["1.9.34", "1.9.4", "", "2", "2.0.0-beta", "2.0.0/../../evil", "v2.0.0", "2.0.0.0"] { assert_eq!(newer(no, "1.9.34"), None, "{no}"); }
    }
}
