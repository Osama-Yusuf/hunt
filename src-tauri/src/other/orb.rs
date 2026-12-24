//! Ask Hunt isn't on this system yet.
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

pub fn status(_: &Ctx) -> Value { json!({ "agents": [] }) }
pub fn terminal(_: &Value) -> Option<crate::sources::TermSpec> { None }
pub async fn preview(_: &Ctx, _: &Value) -> ApiResult<Value> { Err(ApiErr::gone("Not available on this system yet")) }
pub async fn ask(_: Value) -> Response { ApiErr::gone("Not available on this system yet").into_response() }
