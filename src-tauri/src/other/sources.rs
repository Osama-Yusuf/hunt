//! The sources that aren't on this system yet. They find nothing and refuse every action, and
//! page.rs takes their tabs out of the page, so nothing shows a zero that wasn't measured.
use super::TermSpec;
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult};
use serde_json::Value;
use std::path::PathBuf;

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

#[cfg(windows)]
not_yet! {
    sessions Sessions { impl Sessions { pub async fn terminal(&self, _: &Ctx, _: &Value) -> ApiResult<Option<TermSpec>> { Ok(None) } } }
    jobs Jobs {}
    apps Apps {
        impl Apps {
            pub fn last(&self) -> Vec<Value> { vec![] }
            pub async fn icon(&self, _: &Ctx, _: &str) -> Option<PathBuf> { None }
        }
        pub async fn png_icon(_: &str) -> Option<PathBuf> { None }

        /// Hunt itself and what it started (the web view's processes): never killed from its own list
        pub(crate) fn me(pid: &str) -> bool {
            let mine = std::process::id() as i32;
            let mut cur = pid.parse::<i32>().ok();
            for _ in 0..20 {
                match cur { Some(p) if p == mine => return true, Some(p) if p > 1 => cur = crate::procs::read(p).map(|x| x.ppid), _ => return false }
            }
            false
        }
    }
}

not_yet! {
    containers Containers { impl Containers {
        pub fn last(&self) -> Option<Value> { None }
        pub async fn terminal(&self, _: &Ctx, _: &Value) -> ApiResult<Option<TermSpec>> { Ok(None) }
    } }
    coding Coding { impl Coding { pub fn last(&self) -> Vec<Value> { vec![] } } }
    agents Agents { impl Agents {
        pub fn any_running(&self) -> bool { false }
        pub fn terminal(&self, _: &Ctx, _: &Value) -> Option<TermSpec> { None }
    } }
    limits Limits { impl Limits { pub fn last(&self) -> Option<Value> { None } } }
    machines Machines { impl Machines {
        pub async fn record_minutes(&'static self, _: &'static Ctx) {}
        pub(crate) fn reset_minutes(&self) {}
        pub fn picture_path(&self, _: &str) -> Option<PathBuf> { None }
        pub fn terminal(&self, _: &Ctx, _: &Value) -> ApiResult<Option<TermSpec>> { Ok(None) }
    } }
    storage Storage {
        impl Storage {
            pub async fn auto(&'static self, _: &'static Ctx, _: fn(&str, &str)) {}
            pub fn running(&self) -> bool { false }
            pub fn app_icon(&self, _: &str) -> Option<String> { None }
            pub fn dupe_file(&self, _: &str) -> Option<String> { None }
            pub async fn listed_file(&self, _: &Ctx, _: &str) -> Option<String> { None }
            pub fn frame(&self, _: &Ctx, _: &str, _: &str) -> Option<PathBuf> { None }
        }
        pub fn full_disk_access() -> bool { true }
    }
    servers Servers {
        impl Servers {
            pub fn refresh(&self, _: &Ctx) -> (Vec<(i32, String)>, Vec<(String, String)>) { Default::default() }
            pub fn note_ports(&self, _: &Ctx, _: &[Value]) {}
            pub fn list(&self, _: &Ctx) -> Option<Value> { None }
            pub fn stop_owner(&self, _: &Ctx, _: i32, _: Option<i64>) -> Option<ApiResult<()>> { None }
        }
        pub fn owner<'a>(_: i32, _: &crate::table::Table, _: &'a [(i32, String)]) -> Option<&'a str> { None }
    }
    k8s K8s { impl K8s { pub fn terminal(&self, _: &Ctx, _: &Value) -> ApiResult<Option<TermSpec>> { Ok(None) } } }
}

pub mod dupes {
    pub async fn thumb(_: &str, _: u32) -> Option<std::path::PathBuf> { None }
}
