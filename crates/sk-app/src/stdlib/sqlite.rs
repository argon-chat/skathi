use super::{support::*, Profile};
use sk_runtime::redjs::{
    context::ContextId,
    webapi::{domexception, util::*},
};
use std::ffi::c_void;
type G = *mut c_void;

#[cfg(feature = "sqlite")]
use {
    super::{fs, support},
    database::DbState,
    sk_runtime::{
        host,
        redjs::{
            self,
            api::HostArgs,
            glue,
            sqlite::{self as sql, Connection, Value},
        },
    },
    std::{
        cell::{Cell, RefCell},
        rc::{Rc, Weak},
        time::{Duration, Instant},
    },
};

#[cfg(feature = "sqlite")]
#[path = "sqlite/sql.rs"]
mod asynchronous;
#[cfg(feature = "sqlite")]
mod bind;
#[cfg(feature = "sqlite")]
mod database;
#[cfg(feature = "sqlite")]
mod error;
#[cfg(feature = "sqlite")]
mod functions;
#[cfg(feature = "sqlite")]
mod guard;
#[cfg(feature = "sqlite")]
mod pool;
#[cfg(feature = "sqlite")]
mod rows;
#[cfg(feature = "sqlite")]
mod scope;
#[cfg(feature = "sqlite")]
mod statement;
#[cfg(feature = "sqlite")]
mod transaction;
#[cfg(all(feature = "sqlite", not(feature = "mini")))]
pub(super) use guard::limits;
#[cfg(all(feature = "sqlite", test))]
mod tests;

std_fn!(fn unsupported(g, _args) {
    Ok(domexception::throw(
        g,
        "NotSupportedError",
        "This host does not support this SQLite operation",
    ))
});

pub(super) fn forget(id: ContextId) {
    #[cfg(feature = "sqlite")]
    database::forget(id);
    #[cfg(not(feature = "sqlite"))]
    let _ = id;
}

pub(super) unsafe fn install(g: G, std: u64, profile: Profile) {
    // SAFETY: installation runs with the profile's locked context and unpublished module.
    unsafe {
        let module = new_object(g, NULL);
        #[cfg(feature = "sqlite")]
        {
            redjs::context::on_forget(database::forget_context);
            if profile == Profile::Main {
                crate::js::on_reload(|context| forget(context.id()));
            }
            database::install(g, module, profile);
            statement::install(g, module);
            transaction::install(g);
            error::install(g, module);
            asynchronous::install(g, module);
        }
        #[cfg(not(feature = "sqlite"))]
        {
            let _ = profile;
            for name in ["Database", "Statement", "SQLiteError", "SQL"] {
                let c = class(
                    g,
                    &ClassSpec {
                        name,
                        arity: 0,
                        construct: Some(unsupported),
                        parent_proto: 0,
                        methods: &[],
                        getters: &[],
                        accessors: &[],
                    },
                );
                if name == "Database" {
                    static_fn(g, c.ctor, "deserialize", 1, unsupported)
                }
                define(g, module, name, c.ctor, 0);
            }
        }
        freeze(g, module);
        define(g, std, "sqlite", module, 0);
    }
}

#[cfg(all(test, not(feature = "sqlite")))]
#[test]
fn unavailable_constructors() {
    sk_runtime::testing::on_js_thread(|| {
        sk_runtime::JsRuntime::with(|rt| {
            crate::stdlib::install(rt);
            let result = rt
                .ctx()
                .eval(
                    r#"["Database","Statement","SQLiteError","SQL"].every(name=>{
                try{new __sk_std.sqlite[name]()}catch(e){return e.name==="NotSupportedError"}
                return false
            })"#,
                )
                .unwrap();
            assert_eq!(result.as_bool(), Some(true));
        })
    })
}
