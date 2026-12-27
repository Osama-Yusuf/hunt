//! The sources that aren't on this system yet. They find nothing and refuse every action, and
//! page.rs takes their tabs out of the page, so nothing shows a zero that wasn't measured.
use super::TermSpec;
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult};
use serde_json::Value;

macro_rules! not_yet {
    ($($module:ident $Name:ident { $($more:item)* })*) => {$(
        pub mod $module {
            #[allow(unused_imports)]
            use super::*;
            #[derive(Default)]
            pub struct $Name;
            impl $Name {
                pub async fn scan(&self, _: &Ctx) -> ApiResult<Value> { Ok(Value::Null) }
                pub async fn action(&self, _: &Ctx, _: &str, _: &Value) -> ApiResult<Value> { Err(ApiErr::gone("Not available on this system yet")) }
                pub fn quiet(_: &str) -> bool { false }
            }
            $($more)*
        }
    )*};
}

not_yet! {
    agents Agents { impl Agents {
        pub fn any_running(&self) -> bool { false }
        pub fn terminal(&self, _: &Ctx, _: &Value) -> Option<TermSpec> { None }
    } }
    servers Servers {
        impl Servers {
            pub fn refresh(&self, _: &Ctx) -> (Vec<(i32, String)>, Vec<(String, String)>) { Default::default() }
            pub fn note_ports(&self, _: &Ctx, _: &[Value]) {}
            pub fn list(&self, _: &Ctx) -> Option<Value> { None }
            pub fn stop_owner(&self, _: &Ctx, _: i32, _: Option<i64>) -> Option<ApiResult<()>> { None }
        }
        pub fn owner<'a>(_: i32, _: &crate::table::Table, _: &'a [(i32, String)]) -> Option<&'a str> { None }
    }
}

pub mod dupes {
    pub async fn thumb(_: &str, _: u32) -> Option<std::path::PathBuf> { None }
}
