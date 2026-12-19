use super::*;
const MAX_SAFE: i64 = 9_007_199_254_740_991;

pub(super) fn key(g: G, v: u64) -> Js<[u8; 32]> {
    // SAFETY: copy the view while its buffer is held.
    unsafe {
        if let Some(view) = typed_view(g, v)
            && view.kind == 2
        {
            if let Ok(bytes) = view.bytes().try_into() {
                return Ok(bytes);
            }
            return range_error(g, "A SQLite key must have 32 bytes");
        }
        type_error(g, "Use a Uint8Array for the SQLite key")
    }
}
pub(super) fn flag(g: G, options: u64, name: &str, default: bool) -> Js<bool> {
    // SAFETY: option getters are called on the active JS thread.
    unsafe {
        let v = try_option(g, options, name)?;
        Ok(if v == UNDEF { default } else { to_bool(g, v) })
    }
}
pub(super) fn value(g: G, v: u64) -> Js<Value> {
    // SAFETY: the native call frame roots v. No borrowed view escapes this conversion.
    unsafe {
        if matches!(v, NULL | UNDEF) {
            return Ok(Value::Null);
        }
        if matches!(v, TRUE | FALSE) {
            return Ok(Value::Integer((v == TRUE).into()));
        }
        if let Some(n) = dec_f64(v) {
            return Ok(
                if n.fract() == 0.0
                    && n.abs() <= MAX_SAFE as f64
                    && n.to_bits() != (-0.0f64).to_bits()
                {
                    Value::Integer(n as i64)
                } else {
                    Value::Real(n)
                },
            );
        }
        match kind(g, v) {
            KIND_STRING => Ok(Value::Text(string(g, v, "binding")?)),
            KIND_BIGINT => match read_string(g, v).and_then(|s| s.parse().ok()) {
                Some(n) => Ok(Value::Integer(n)),
                None => range_error(g, "SQLite integers must fit in a signed 64-bit integer"),
            },
            _ => {
                if let Some(view) = buffer_source(g, v) {
                    return Ok(Value::Blob(view.bytes().to_vec()));
                }
                if let Some(region) = super::super::memory::region_of(g, v, &"SQLite binding")? {
                    return Ok(Value::Blob(region.bytes().to_vec()));
                }
                type_error(
                    g,
                    "Unsupported SQLite value. For a Date, pass toISOString() or getTime()",
                )
            }
        }
    }
}
pub(super) fn integer(g: G, n: i64, safe: bool, after_write: bool) -> Js<u64> {
    // SAFETY: conversion runs on the owning JS thread.
    unsafe {
        if safe || (after_write && n.unsigned_abs() > MAX_SAFE as u64) {
            return big_int(g, n);
        }
        if n.unsigned_abs() > MAX_SAFE as u64 {
            return range_error(
                g,
                "Enable safeIntegers to read this SQLite integer without rounding",
            );
        }
        Ok(enc_f64(n as f64))
    }
}
pub(super) fn js(g: G, v: Value, safe: bool) -> Js<u64> {
    // SAFETY: JS receives a fresh copy. The typed array is initialized before script can run.
    unsafe {
        match v {
            Value::Null => Ok(NULL),
            Value::Integer(n) => integer(g, n, safe, false),
            Value::Real(n) => Ok(enc_f64(n)),
            Value::Text(s) => Ok(js_string(g, &s)),
            Value::Blob(b) => {
                let (array, data) = typed_array(g, 2, b.len())?;
                data.copy_from_slice(&b);
                Ok(array)
            }
        }
    }
}
fn named(g: G, object: u64, key: &str) -> Js<Option<u64>> {
    // SAFETY: the plain object and key are rooted by the current call.
    unsafe {
        let mut exc = UNDEF;
        match glue::rjs_has_own_v(g, object, js_string(g, key), &mut exc) {
            0 => Ok(None),
            1 => try_option(g, object, key).map(Some),
            _ => Err(error::throw(g, exc)),
        }
    }
}
pub(super) fn apply(
    g: G,
    st: &sql::Statement,
    args: &HostArgs,
    start: u32,
    strict: bool,
) -> Js<()> {
    st.clear();
    let count = st.params_count();
    let n = args.argc().saturating_sub(start);
    let first = args.arg(start).0;
    // SAFETY: argument access and named getters run under the busy guard.
    unsafe {
        let is_named = n == 1 && glue::rjs_plain_object(g, first) != 0;
        if !is_named && strict && n != count as u32 {
            return type_error(g, "Supply one SQLite binding for each parameter");
        }
        for i in 1..=count {
            let v = if is_named {
                let name = st.parameter_name(i).unwrap_or_default();
                let mut v = named(g, first, &name)?;
                if v.is_none()
                    && let Some(short) = name.strip_prefix(['$', ':', '@'])
                {
                    v = named(g, first, short)?
                }
                if strict && v.is_none() {
                    return type_error(g, &format!("Supply a value for SQLite parameter {name}"));
                }
                v.unwrap_or(UNDEF)
            } else {
                args.arg(start + i as u32 - 1).0
            };
            if kind(g, v) == KIND_STRING {
                let mut info = glue::RjsStr::default();
                if glue::rjs_string_info(g, v, &mut info) != glue::OK {
                    return type_error(g, "Cannot read this SQL text binding");
                }
                // The string cell remains live until binding has copied its code units.
                let text = if info.len == 0 {
                    sql::ValueRef::Text("")
                } else if info.is8bit != 0 {
                    sql::ValueRef::Latin1(std::slice::from_raw_parts(
                        info.ptr.cast(),
                        info.len as usize,
                    ))
                } else {
                    sql::ValueRef::Utf16(std::slice::from_raw_parts(
                        info.ptr.cast(),
                        info.len as usize,
                    ))
                };
                error::result(g, st.bind(i, text))?;
                std::hint::black_box(v);
            } else if let Some(view) = buffer_source(g, v) {
                error::result(g, st.bind(i, sql::ValueRef::Blob(view.bytes())))?;
            } else if let Some(region) = super::super::memory::region_of(g, v, &"SQLite binding")? {
                error::result(g, st.bind(i, sql::ValueRef::Blob(region.bytes())))?;
            } else {
                error::result(g, st.bind(i, value(g, v)?.as_ref()))?
            }
        }
        Ok(())
    }
}
pub(super) fn changes(g: G, db: &Connection, safe: bool) -> Js<u64> {
    let (changes, id) = db.changes();
    // SAFETY: a new object in the calling context.
    unsafe {
        let result = new_object(g, UNDEF);
        define(g, result, "changes", enc_f64(changes as f64), 0);
        define(g, result, "lastInsertRowid", integer(g, id, safe, true)?, 0);
        Ok(result)
    }
}
