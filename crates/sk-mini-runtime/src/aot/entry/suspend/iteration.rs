use super::super::{arrays, collections, enumeration, keyed, numbers, objects, strings};
use super::{calls, Calls, Header, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF};
use crate::aot::abi::{js, op, resume_mode, suspended_iteration_kind, ty};
use redjs::webapi::util::{dec_f64, enc_bool, enc_f64, enc_i32, FALSE, NULL, TRUE};

pub(super) fn get(c: &mut Calls<'_>, object: u64, name: &str) -> Result<u64, String> {
    let key = c.layout.intern(&c.image, name)?;
    Ok(objects::get(c, object, key)?.unwrap_or(UNDEF))
}

fn state(c: &mut Calls<'_>, fields: &[u64]) -> Result<u64, String> {
    let mut words = super::heap_words(fields.len(), 0)?;
    words[super::PREFIX..].copy_from_slice(fields);
    Ok(c.vm.alloc_native(NativeCell::Object(words))?.bits)
}

fn fields<'a, const N: usize>(
    c: &'a mut Calls<'_>,
    state: u64,
) -> Result<&'a mut [u64; N], String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(state) else {
        return Err("Invalid suspended iterator.".into());
    };
    o.get_mut(super::PREFIX..)
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| "Invalid AOT iteration state.".into())
}

fn at(
    c: &mut Calls<'_>,
    subject: u64,
    position: u64,
    table: u64,
    kind: u32,
    before: bool,
) -> Result<u64, String> {
    let mut iterator = subject;
    let mut next = position;
    let mut done = false;
    match kind {
        suspended_iteration_kind::KEYS
        | suspended_iteration_kind::VALUES
        | suspended_iteration_kind::ENTRIES => {
            let pos =
                dec_f64(position).ok_or("Expected an AOT iteration position.")? + f64::from(before);
            done = pos >= (1u64 << 35) as f64;
            let mut mapped = false;
            iterator = match c.vm.native_cell(subject) {
                Some(NativeCell::Collection(o)) => {
                    mapped = true;
                    let method = match (Header::kind(o[0]) == ty::JS_MAP, kind) {
                        (true, suspended_iteration_kind::KEYS) => js::MAP_PROTO_KEYS,
                        (true, suspended_iteration_kind::VALUES) => js::MAP_PROTO_VALUES,
                        (true, _) => js::MAP_PROTO_ENTRIES,
                        (false, suspended_iteration_kind::ENTRIES) => js::SET_PROTO_ENTRIES,
                        _ => js::SET_PROTO_VALUES,
                    };
                    collections::iterator_call(c, method, subject)?
                }
                Some(NativeCell::String(_)) => strings::string_iterator(c, subject)?,
                _ => arrays::create_iterator(c, subject, kind)?,
            };
            let has_table = mapped && c.vm.native_cell(table).is_some();
            let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(iterator) else {
                return Err("Invalid AOT iteration subject.".into());
            };
            o[2] = enc_i32(if done { -1 } else { pos as i32 });
            if has_table {
                o[4] = table;
            }
            next = TRUE;
        }
        suspended_iteration_kind::STATE => {
            next = FALSE;
            if let Some(NativeCell::Array(a)) = c.vm.native_cell(subject) {
                let mut values = a.elements();
                iterator = values.next().ok_or("Missing iterator in saved state.")?;
                next = values.next().ok_or("Missing next method in saved state.")?;
                done = values.next() == Some(TRUE);
            }
        }
        suspended_iteration_kind::PROTOCOL => done = table == TRUE,
        suspended_iteration_kind::MATCHES => {
            let unicode =
                get(c, position, "unicode")? == TRUE || get(c, position, "unicodeSets")? == TRUE;
            iterator = strings::match_iterator(c, position, subject, true, unicode)?;
            next = TRUE;
        }
        _ => return Err("Unknown AOT suspended iteration kind.".into()),
    }
    if matches!(next, TRUE | FALSE) || dec_f64(next).is_some() {
        next = get(c, iterator, "next")?;
    }
    state(c, &[iterator, next, enc_bool(done), enc_i32(0)])
}

#[repr(C)]
struct Step {
    done: u64,
    value: u64,
}

impl Step {
    fn new(done: bool, value: u64) -> Self {
        Self {
            done: enc_bool(done),
            value,
        }
    }
    fn finish(c: &mut Calls<'_>, result: Result<Self, String>) -> Self {
        result.unwrap_or_else(|e| Self::new(true, c.fail(e)))
    }
}

fn close(c: &mut Calls<'_>, state: u64, ignore: bool) -> Result<u64, String> {
    let [iterator, _, done, _] = fields(c, state)?;
    if *done == TRUE {
        return Ok(0);
    }
    *done = TRUE;
    let iterator = *iterator;
    let f = get(c, iterator, "return")?;
    if !matches!(f, NULL | UNDEF) {
        let result = c.host_call(f, iterator, &[])?;
        if !ignore && !numbers::is_object(c, result) {
            return Err("Iterator.return must return an object.".into());
        }
    }
    Ok(0)
}

fn step(c: &mut Calls<'_>, state: u64, input: Option<(u32, u64)>) -> Result<Step, String> {
    let [iterator, next, done, _] = *fields(c, state)?;
    let (method, args) = if let Some((mode, sent)) = input {
        let f = match mode {
            resume_mode::NEXT => next,
            resume_mode::THROW => get(c, iterator, "throw")?,
            resume_mode::RETURN => get(c, iterator, "return")?,
            _ => return Err("Unknown iterator resume mode.".into()),
        };
        if matches!(f, NULL | UNDEF) {
            if mode == resume_mode::RETURN {
                return Ok(Step::new(true, sent));
            }
            if mode == resume_mode::THROW {
                close(c, state, false)?;
                return Err("The delegated iterator has no throw method.".into());
            }
        }
        (f, Some(sent))
    } else {
        if done == TRUE {
            return Ok(Step::new(true, UNDEF));
        }
        fields::<4>(c, state)?[2] = TRUE;
        (next, None)
    };
    let record = c.host_call(method, iterator, args.as_slice())?;
    if !numbers::is_object(c, record) {
        return Err("Iterator methods must return an object.".into());
    }
    let done = get(c, record, "done")?;
    let done = c.truthy(done);
    let value = if done && input.is_none() {
        UNDEF
    } else {
        get(c, record, "value")?
    };
    fields::<4>(c, state)?[2] = enc_bool(done);
    Ok(Step::new(done, value))
}

operation!(value open(c, subject: u64) {
    let symbol = c.bindings.intrinsics[&js::SYMBOL_ITERATOR].bits;
    let method = keyed::read(c, subject, symbol)?;
    let iterator = c.host_call(method, subject, &[])?;
    if !numbers::is_object(c, iterator) {
        return Err("Iterator method must return an object.".into());
    }
    let next = get(c, iterator, "next")?;
    state(c, &[iterator, next, FALSE, enc_i32(0)])
});

operation!(word close_iteration(c, s: u64) {
    close(c, s, false)
});
operation!(word close_after_throw(c, s: u64) {
    let _ = close(c, s, true);
    Ok(0)
});
operation!(word suspended(
    c,
    subject: u64,
    position: u64,
    table: u64,
    kind: u32,
    before: u32
) {
    at(c, subject, position, table, kind, before != 0)
});

unsafe extern "sysv64" fn step_iteration(p: *const *const RuntimeTable, state: u64) -> Step {
    // SAFETY: the stub retains the active instance and state until both results are read.
    let c = unsafe { calls(p) };
    let result = step(c, state, None);
    Step::finish(c, result)
}
unsafe extern "sysv64" fn step_delegation(
    p: *const *const RuntimeTable,
    state: u64,
    sent: u64,
    mode: u32,
) -> Step {
    // SAFETY: the active image holds the iterator and sent value.
    let c = unsafe { calls(p) };
    let result = step(c, state, Some((mode, sent)));
    Step::finish(c, result)
}

operation!(word suspended_enumeration(c, enumerator: u64, position: u64) {
    state(c, &[enumerator, position])
});
operation!(value open_enumeration(c, object: u64) {
    let enumerator = enumeration::create(c, object)?;
    state(c, &[enumerator, enc_i32(0)])
});

unsafe extern "sysv64" fn step_enumeration(
    p: *const *const RuntimeTable,
    state: u64,
    object: u64,
) -> Step {
    // SAFETY: both arguments are retained by the executing enumeration stub.
    let c = unsafe { calls(p) };
    let result = (|| {
        let [enumerator, position] = *fields(c, state)?;
        let position = dec_f64(position).ok_or("Invalid AOT enumeration position.")? as u64;
        let (key, pos) = enumeration::advance(c, enumerator, object, position)?;
        fields::<2>(c, state)?[1] = enc_f64((pos + 1) as f64);
        Ok(if key == 0 {
            Step::new(true, c.vm.alloc_native(NativeCell::string(""))?.bits)
        } else {
            Step::new(false, key)
        })
    })();
    Step::finish(c, result)
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::OPEN_ITERATION] = open as *const ();
    slots[op::OPEN_DELEGATION] = open as *const ();
    slots[op::STEP_ITERATION] = step_iteration as *const ();
    slots[op::STEP_DELEGATION] = step_delegation as *const ();
    slots[op::CLOSE_ITERATION] = close_iteration as *const ();
    slots[op::CLOSE_ITERATION_AFTER_THROW] = close_after_throw as *const ();
    slots[op::NEW_SUSPENDED_ITERATION] = suspended as *const ();
    slots[op::NEW_SUSPENDED_ENUMERATION] = suspended_enumeration as *const ();
    slots[op::OPEN_ENUMERATION] = open_enumeration as *const ();
    slots[op::STEP_ENUMERATION] = step_enumeration as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        entry::{callbacks, tests::compile, Instance},
        Image,
    };

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn saved_iteration_positions_and_protocol_close() {
        let bytes = compile(
            r#"
            globalThis.items=[10,20,30];
            globalThis.tracker={
                [Symbol.iterator](){
                    return {next:(n=0)=>({done:false,value:n+1}),return(){globalThis.closed++;return {done:true};}};
                }
            };
            globalThis.closed=0;
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: this fixture remains pinned until all iterator callbacks have returned.
        unsafe {
            m.context();
            m.evaluate(1).unwrap();
        }
        let items = m.global("items").unwrap();
        let tracker = m.global("tracker").unwrap();
        callbacks::with_frame(&mut m.vm, |c| {
            let state = at(
                c,
                items.bits,
                enc_i32(0),
                0,
                suspended_iteration_kind::VALUES,
                true,
            )?;
            assert_eq!(step(c, state, None)?.value, enc_i32(20));
            assert_eq!(step(c, state, None)?.value, enc_i32(30));
            assert_eq!(step(c, state, None)?.done, TRUE);
            // SAFETY: the active context and all handles outlive these synchronous ABI calls.
            let state = c.run_native(|p| unsafe {
                let p = p.cast();
                let state = open(p, tracker.bits).value;
                assert_eq!(step_iteration(p, state).value, enc_i32(1));
                assert_eq!(
                    step_delegation(p, state, enc_i32(41), resume_mode::NEXT).value,
                    enc_i32(42)
                );
                close_iteration(p, state);
                close_after_throw(p, state);
                assert_eq!(step_iteration(p, state).done, TRUE);
                open_enumeration(p, items.bits).value
            })?;
            let [enumerator, _] = *fields(c, state)?;
            // SAFETY: the enumerator belongs to the same image and the source remains rooted.
            let name = c.run_native(|p| unsafe {
                let p = p.cast();
                let saved = suspended_enumeration(p, enumerator, enc_i32(2));
                let key = step_enumeration(p, saved, items.bits);
                assert_eq!(key.done, FALSE);
                assert_eq!(step_enumeration(p, saved, items.bits).done, TRUE);
                key.value
            })?;
            let Some(NativeCell::String(s)) = c.vm.native_cell(name) else {
                panic!()
            };
            assert_eq!(s.to_string_lossy(), "2");
            Ok(())
        })
        .unwrap();
        assert_eq!(m.global("closed").unwrap().as_number(), Some(1.));
    }
}
