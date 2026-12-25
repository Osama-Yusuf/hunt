//! Making clusters on this computer isn't here yet; page.rs leaves its script out. Reading the ones you have is k8s.rs.
use super::K8s;
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult};
use serde_json::{json, Value};

#[derive(Default)]
pub struct Clusters;

fn not_yet() -> ApiErr { ApiErr::gone("Not available on this system yet") }
pub fn demo() -> Value { json!({ "clusters": [] }) }
pub fn demo_plan(_: &Value) -> ApiResult<Value> { Err(not_yet()) }

impl Clusters {
    pub async fn action(&self, _: &K8s, _: &Ctx, _: &str, _: &Value) -> ApiResult<Value> { Err(not_yet()) }
    pub fn install(_: &Value) -> ApiResult<crate::sources::TermSpec> { Err(not_yet()) }
}
