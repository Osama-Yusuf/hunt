//! Request schemas shared by HTTP and in-process source actions.
use crate::util::{ApiErr, ApiResult};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

fn default_on_null<'de, D, T>(d: D) -> Result<T, D::Error>
where D: Deserializer<'de>, T: Deserialize<'de> + Default {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

fn strings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let values: Vec<Value> = default_on_null(d)?;
    Ok(values.into_iter().filter_map(|v| match v {
        Value::String(s) => Some(s),
        _ => None,
    }).collect())
}

pub(super) fn decode<'a, T: Deserialize<'a>>(body: &'a Value) -> ApiResult<T> {
    T::deserialize(body).map_err(|e| ApiErr::bad(format!("Invalid action body: {e}")))
}

#[derive(Deserialize)]
pub(super) struct ProcessSelection {
    #[serde(default)]
    pid: Value,
    pub started: Option<i64>,
    pub force: Option<bool>,
}

impl ProcessSelection {
    pub fn pid(&self) -> ApiResult<i32> {
        crate::util::pid_of(&self.pid).ok_or_else(|| ApiErr::bad("Invalid PID"))
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct CleanStep {
    #[serde(deserialize_with = "default_on_null")]
    pub id: String,
    #[serde(deserialize_with = "default_on_null")]
    pub step: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct TrashSelection {
    #[serde(deserialize_with = "default_on_null")]
    pub path: String,
    #[serde(deserialize_with = "default_on_null")]
    pub volume: String,
}

/// A few seconds of a file compressed, for the open sheet `sheet`
#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct CompressTry {
    #[serde(deserialize_with = "default_on_null")]
    pub path: String,
    #[serde(deserialize_with = "default_on_null")]
    pub preset: String,
    #[serde(deserialize_with = "default_on_null")]
    pub sheet: String,
}

#[derive(Deserialize)]
pub(super) struct CompressRequest {
    pub items: Vec<CompressItem>,
}

/// `estimate` is the size a sample gave, 0 when none was made
#[derive(Deserialize)]
pub(super) struct CompressItem {
    pub path: String,
    pub preset: String,
    #[serde(default, deserialize_with = "default_on_null")]
    pub estimate: u64,
}

/// What to do with a job: cancel, keep, replace, discard, or clear it off the list (0: every finished one)
#[derive(Deserialize)]
pub(super) struct CompressChoice {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub choice: String,
}

/// Storage's largest files: every filter is optional. `age` is days since last changed, `min` bytes
#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct LargeQuery {
    #[serde(deserialize_with = "default_on_null")]
    pub volume: String,
    #[serde(deserialize_with = "default_on_null")]
    pub kind: String,
    #[serde(deserialize_with = "default_on_null")]
    pub folder: String,
    #[serde(deserialize_with = "default_on_null")]
    pub q: String,
    #[serde(deserialize_with = "default_on_null")]
    pub sort: String,
    #[serde(deserialize_with = "default_on_null")]
    pub age: u32,
    #[serde(deserialize_with = "default_on_null")]
    pub min: u64,
    #[serde(deserialize_with = "default_on_null")]
    pub limit: usize,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct DuplicateSelection {
    // Older clients can send mixed arrays. Only paths participate in cleanup.
    #[serde(deserialize_with = "strings")]
    pub paths: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct UninstallSelection {
    #[serde(deserialize_with = "default_on_null")]
    pub id: String,
    #[serde(deserialize_with = "default_on_null")]
    pub keep_app: bool,
    #[serde(deserialize_with = "strings")]
    pub picks: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct ThinningRequest {
    pub confirmed: Option<bool>,
    pub bytes: Option<u64>,
}

#[cfg(test)]
#[test]
fn pid_errors_are_consistent_for_all_json_shapes() {
    use serde_json::json;
    for pid in [Value::Null, json!(true), json!([]), json!({}), json!(1.5),
                json!(2147483648_i64), json!(-1), json!("+1"), json!("")] {
        let selection: ProcessSelection = decode(&json!({"pid":pid})).unwrap();
        let err = selection.pid().unwrap_err();
        assert_eq!((err.status, err.msg.as_str()), (400, "Invalid PID"));
    }
    for pid in [json!(123), json!("123")] {
        assert_eq!(decode::<ProcessSelection>(&json!({"pid":pid})).unwrap().pid().unwrap(), 123);
    }
}

#[cfg(test)]
#[test]
fn storage_selections_accept_null_and_skip_only_non_string_items() {
    use serde_json::json;
    for body in [json!({}), json!({"id":null, "keepApp":null, "picks":null})] {
        let selection: UninstallSelection = decode(&body).unwrap();
        assert!(selection.id.is_empty() && !selection.keep_app && selection.picks.is_empty());
    }
    let mixed = json!(["a", false, {}, null, ["nested"], "a", "b"]);
    assert_eq!(decode::<DuplicateSelection>(&json!({"paths":mixed})).unwrap().paths, ["a", "a", "b"]);
    assert_eq!(decode::<UninstallSelection>(&json!({"picks":mixed})).unwrap().picks, ["a", "a", "b"]);
    assert!(decode::<DuplicateSelection>(&json!({"paths":"a"})).is_err());
    assert!(decode::<UninstallSelection>(&json!({"keepApp":"yes"})).is_err());
    assert_eq!(decode::<CleanStep>(&json!({"step":null})).unwrap().step, "");
    assert_eq!(decode::<TrashSelection>(&json!({"volume":null})).unwrap().volume, "");
}
