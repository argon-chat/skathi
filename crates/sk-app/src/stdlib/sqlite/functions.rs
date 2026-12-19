use super::*;
use database::db;
use sql::{FunctionOptions, Operation, Phase};

fn register(g: G, args: &HostArgs, aggregate: bool) -> Js<u64> {
    let obj = args.this().0;
    let db = db(g, obj)?;
    let _busy = db.enter(g, obj)?;
    let conn = db.conn(g)?;
    // SAFETY: the receiver is rooted by the caller, including throughout option getters.
    unsafe {
        let name = string(g, args.arg(0).0, "function name")?;
        let options = if aggregate || args.argc() > 2 {
            args.arg(1).0
        } else {
            UNDEF
        };
        let f = if aggregate {
            try_option(g, options, "step")?
        } else {
            args.arg(if options == UNDEF { 1 } else { 2 }).0
        };
        if kind(g, f) != KIND_FUNCTION {
            return type_error(g, "Pass a SQLite function or aggregate step callback");
        }
        let callbacks = new_object(g, NULL);
        define(g, callbacks, "step", f, 0);
        let mut window = false;
        if aggregate {
            for key in ["start", "inverse", "result"] {
                let v = try_option(g, options, key)?;
                if key != "start" && v != UNDEF && kind(g, v) != KIND_FUNCTION {
                    return type_error(g, "Use functions for inverse and result");
                }
                if key == "inverse" {
                    window = v != UNDEF
                }
                define(g, callbacks, key, v, 0);
            }
        }
        let arity = if bind::flag(g, options, "varargs", false)? {
            -1
        } else {
            let n = count(g, try_option(g, f, "length")?, "function length")?
                .saturating_sub(aggregate as usize);
            if n > 1000 {
                return range_error(g, "SQLite functions take at most 1000 arguments");
            }
            n as i32
        };
        let opts = FunctionOptions {
            arity,
            deterministic: bind::flag(g, options, "deterministic", false)?,
            innocuous: bind::flag(g, options, "innocuous", false)?,
            direct_only: bind::flag(g, options, "directOnly", false)?,
        };
        let safe = bind::flag(g, options, "safeIntegers", db.safe)?;
        let key = (name.to_ascii_lowercase(), arity);
        let index = {
            let slots = db.callbacks.borrow();
            slots.get(&key).copied().unwrap_or(slots.len() as u32)
        };
        let id = db.id;
        let invoke = move |phase, acc: &mut u64, values: &[Value]| {
            let Some((g, obj)) = guard::current(id) else {
                return Err("SQLite callback outside its execution".into());
            };
            let failed = slot_get(g, obj, "sqlFailed") == TRUE;
            let result = if failed {
                Ok(Value::Null)
            } else {
                let callbacks = get_i(g, slot_get(g, obj, "sqlCallbacks"), index);
                callback(g, obj, callbacks, phase, acc, values, safe)
            };
            if phase == Phase::Final && *acc != 0 {
                let groups = slot_get(g, obj, "sqlGroups");
                // Finalized groups form a free list within the rooted array.
                let index = (*acc - 1) as u32;
                glue::rjs_define_index(g, groups, index, slot_get(g, obj, "freeGroup"));
                slot_set(g, obj, "freeGroup", enc_f64(index as f64));
                *acc = 0;
            }
            if failed {
                return Err("SQLite callback failed".into());
            }
            result.map_err(|_| {
                let exception = tasks::pending_exception(g);
                slot_set(g, obj, "sqlError", exception);
                slot_set(g, obj, "sqlFailed", TRUE);
                "SQLite callback failed".into()
            })
        };
        if aggregate {
            error::result(g, conn.aggregate(&name, opts, window, invoke))?
        } else {
            error::result(
                g,
                conn.function(&name, opts, move |args| invoke(Phase::Call, &mut 0, args)),
            )?
        }
        db.callbacks.borrow_mut().insert(key, index);
        glue::rjs_define_index(g, slot_get(g, obj, "sqlCallbacks"), index, callbacks);
        Ok(obj)
    }
}
std_fn!(pub(super) fn function(g, args) {
    register(g, &args, false)
});
std_fn!(pub(super) fn aggregate(g, args) {
    register(g, &args, true)
});

fn callback(
    g: G,
    obj: u64,
    callbacks: u64,
    phase: Phase,
    acc: &mut u64,
    values: &[Value],
    safe: bool,
) -> Js<Value> {
    // SAFETY: the busy guard keeps obj live. The JS array roots converted arguments across GC.
    unsafe {
        let groups = slot_get(g, obj, "sqlGroups");
        let roots = new_array(g);
        let mut args = Vec::with_capacity(values.len() + 1);
        let invoke = |f, argv: &[u64]| call(g, f, UNDEF, argv).map_err(|e| error::throw(g, e));
        if phase != Phase::Call {
            if *acc == 0 {
                let start = get(g, callbacks, "start");
                let initial = if kind(g, start) == KIND_FUNCTION {
                    invoke(start, &[])?
                } else if start == UNDEF {
                    NULL
                } else {
                    start
                };
                let index = if let Some(free) = dec_f64(slot_get(g, obj, "freeGroup")) {
                    let index = free as u32;
                    slot_set(g, obj, "freeGroup", get_i(g, groups, index));
                    index
                } else {
                    array_len(g, groups)
                };
                glue::rjs_define_index(g, groups, index, initial);
                *acc = u64::from(index) + 1;
            }
            let current = get_i(g, groups, (*acc - 1) as u32);
            if matches!(phase, Phase::Final | Phase::Value) {
                let result = get(g, callbacks, "result");
                return bind::value(
                    g,
                    if result == UNDEF {
                        current
                    } else {
                        invoke(result, &[current])?
                    },
                );
            }
            args.push(current);
        }
        for v in values {
            let arg = bind::js(g, v.clone(), safe)?;
            glue::rjs_define_index(g, roots, args.len() as u32, arg);
            args.push(arg);
        }
        let f = get(
            g,
            callbacks,
            if phase == Phase::Inverse {
                "inverse"
            } else {
                "step"
            },
        );
        let result = invoke(f, &args)?;
        std::hint::black_box(roots);
        if phase == Phase::Call {
            return bind::value(g, result);
        }
        if result != UNDEF {
            glue::rjs_define_index(g, groups, (*acc - 1) as u32, result);
        }
        Ok(Value::Null)
    }
}

pub(super) fn hook(conn: &mut Connection, id: usize, safe: bool) {
    conn.update_hook(move |op, schema, table, rowid| {
        let Some((g, obj)) = guard::current(id) else {
            return;
        };
        let name = match op {
            Operation::Insert => "onInsert",
            Operation::Update => "onUpdate",
            Operation::Delete => "onDelete",
        };
        // SAFETY: the guard supplies only the active database on this thread.
        unsafe {
            let f = slot_get(g, obj, name);
            if kind(g, f) != KIND_FUNCTION {
                return;
            }
            let Ok(rowid) = bind::integer(g, rowid, safe, true) else {
                return;
            };
            if let Err(e) = call(
                g,
                f,
                obj,
                &[obj, js_string(g, table), rowid, js_string(g, schema)],
            ) {
                let _ = call(g, get(g, host::global(g), "reportError"), UNDEF, &[e]);
            }
        }
    })
}
macro_rules! hook{
    ($get:ident,$set:ident,$key:literal)=>{
        std_fn!(pub(super) fn $get(g, args) {
            let obj = args.this().0;
            let db = db(g, obj)?;
            let _guard = db.enter(g, obj)?;
            db.conn(g)?;
            let v = slot_get(g, obj, $key);
            Ok(if v == UNDEF { NULL } else { v })
        });
        std_fn!(pub(super) fn $set(g, args) {
            let obj = args.this().0;
            let db = db(g, obj)?;
            let _guard = db.enter(g, obj)?;
            db.conn(g)?;
            let v = args.arg(0).0;
            if v != NULL && kind(g, v) != KIND_FUNCTION {
                return type_error(g, "Use a function or null for a SQLite hook");
            }
            slot_set(g, obj, $key, v);
            Ok(UNDEF)
        });
    };
}
hook!(insert, set_insert, "onInsert");
hook!(update, set_update, "onUpdate");
hook!(delete, set_delete, "onDelete");
