//! Browse apps isn't on this system yet: nothing Hunt sees was installed by it, and page.rs takes its button out.
use super::*;

#[derive(Default)]
pub struct Market;

impl Containers {
    pub(super) fn mark_apps(&self, _: &Ctx, _: &mut Value) {}
    pub(super) fn update_compose(&self, _: &Ctx, _: &str) -> ApiResult<()> { Ok(()) }
    pub(super) fn env_keys(&self, _: &Ctx, _: &str) -> Vec<String> { vec![] }
    pub(super) async fn market_action(&self, _: &Ctx, _: &str, _: &Value) -> ApiResult<Value> { Err(ApiErr::gone("Not available on this system yet")) }
}
