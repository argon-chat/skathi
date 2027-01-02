use super::{
    calls, descriptors, own, parent, proxy, uid_key, Calls, Header, InstancePtr, NativeCell,
    OperationResult, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::{op, put_mode, ty};
use redjs::webapi::util::{enc_bool, NULL};

pub(in super::super) enum Lookup {
    Data(u64),
    Accessor([u64; 2]),
    Absent,
    Slow,
}

// These probes may not execute JS. Empty (zero) asks the image to retry on its slow path.
pub(in super::super) fn lookup(c: &Calls<'_>, mut base: u64, key: u32, own_only: bool) -> Lookup {
    for _ in 0..256 {
        if proxy::of(c, base).is_some() || !super::super::numbers::is_object(c, base) {
            return Lookup::Slow;
        }
        match own(c, base, key) {
            Ok(Some(value)) => {
                return descriptors::accessor_for(c, base, key, value)
                    .map_or(Lookup::Data(value), Lookup::Accessor)
            }
            Ok(None) => {}
            Err(_) => return Lookup::Slow,
        }
        if base == c.globals.object.bits
            || matches!(
                c.vm.native_cell(base),
                Some(NativeCell::Host(..) | NativeCell::Method(..) | NativeCell::Closure(_))
            )
        {
            return Lookup::Slow;
        }
        if own_only {
            return Lookup::Absent;
        }
        base = parent(c, base);
        if base == NULL {
            return Lookup::Absent;
        }
    }
    Lookup::Slow
}

impl Lookup {
    fn value(self) -> u64 {
        match self {
            Self::Data(value) => value,
            Self::Absent => UNDEF,
            Self::Slow | Self::Accessor(_) => 0,
        }
    }
}

#[skathi_macros::aot_fn]
unsafe fn before_loop<const OP: usize>(p: InstancePtr, base: u64, key: u32) -> u64 {
    // SAFETY: the stub holds the receiver and its identifier alive until this lookup returns.
    let c = unsafe { calls(p) };
    let found = lookup(c, base, key, false);
    match OP {
        op::HAS_BEFORE_LOOP => match found {
            Lookup::Slow => 0,
            Lookup::Absent => enc_bool(false),
            _ => enc_bool(true),
        },
        op::GETTER_BEFORE_LOOP | op::SETTER_BEFORE_LOOP => match found {
            Lookup::Accessor(pair) => pair[usize::from(OP == op::SETTER_BEFORE_LOOP)],
            _ => UNDEF,
        },
        _ => found.value(),
    }
}

#[skathi_macros::aot_fn]
unsafe fn generic(p: InstancePtr, base: u64, uid: *const u8) -> u64 {
    // SAFETY: GetGeneric supplies a live UniquedStringImpl owned by the active frame.
    let c = unsafe { calls(p) };
    let Ok(key) = (unsafe { uid_key(c, uid) }) else {
        return 0;
    };
    lookup(c, base, key, false).value()
}

pub(in super::super) fn get_own(c: &mut Calls<'_>, base: u64, key: u32) -> Result<u64, String> {
    let target = proxy::checked_target(c, base)?;
    if let Some(value) = super::access::resolved_own(c, target, key)? {
        return match descriptors::accessor_for(c, target, key, value) {
            Some([UNDEF, _]) => Ok(UNDEF),
            Some([getter, _]) => c.host_call(getter, base, &[]),
            None => Ok(value),
        };
    }
    if let Some(&NativeCell::Host(_, handle) | &NativeCell::Method(_, handle)) =
        c.vm.native_cell(target)
        && let Some(name) = c.layout.name(&c.image, key)
        && c.vm.host_descriptor(handle, &name).is_some()
    {
        return Ok(c.host_get(handle, key)?.unwrap_or(UNDEF));
    }
    Ok(UNDEF)
}

#[skathi_macros::aot_fn]
unsafe fn get_own_property(p: InstancePtr, base: u64, key: u32) -> OperationResult {
    // SAFETY: the caller keeps the object rooted across its own getter.
    let c = unsafe { calls(p) };
    let value = get_own(c, base, key).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

fn half(c: &Calls<'_>, cell: u64, setter: bool) -> Result<u64, String> {
    let Some(NativeCell::Object(words)) = c.vm.native_cell(cell) else {
        return Err("Expected an AOT accessor pair.".into());
    };
    if words.len() < 3 || Header::kind(words[0]) != ty::GETTER_SETTER {
        return Err("Expected an AOT accessor pair.".into());
    }
    Ok(words[1 + usize::from(setter)])
}

#[skathi_macros::aot_fn]
unsafe fn call_getter(p: InstancePtr, base: u64, cell: u64, _reason: u32) -> OperationResult {
    // SAFETY: the image roots the receiver and the GetterSetter cell across the call.
    let c = unsafe { calls(p) };
    let value = half(c, cell, false)
        .and_then(|getter| match getter {
            0 | UNDEF => Ok(UNDEF),
            _ => c.host_call(getter, base, &[]),
        })
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn call_setter(
    p: InstancePtr,
    base: u64,
    cell: u64,
    value: u64,
    mode: u32,
    _reason: u32,
) -> u64 {
    // SAFETY: the active frame roots the receiver, value and accessor pair.
    let c = unsafe { calls(p) };
    let result = half(c, cell, true).and_then(|setter| match setter {
        0 | UNDEF if mode == put_mode::STRICT => {
            Err("Cannot assign to a getter-only property.".into())
        }
        0 | UNDEF => Ok(UNDEF),
        _ => c.host_call(setter, base, &[value]),
    });
    if let Err(e) = result {
        c.fail(e);
    }
    0
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::READ_RUNNING_NO_CODE] = before_loop::<{ op::READ_BEFORE_LOOP }> as *const ();
    slots[op::READ_BEFORE_LOOP] = before_loop::<{ op::READ_BEFORE_LOOP }> as *const ();
    slots[op::HAS_BEFORE_LOOP] = before_loop::<{ op::HAS_BEFORE_LOOP }> as *const ();
    slots[op::GETTER_BEFORE_LOOP] = before_loop::<{ op::GETTER_BEFORE_LOOP }> as *const ();
    slots[op::SETTER_BEFORE_LOOP] = before_loop::<{ op::SETTER_BEFORE_LOOP }> as *const ();
    slots[op::GET_GENERIC] = generic as *const ();
    slots[op::GET_OWN_PROPERTY] = get_own_property as *const ();
    slots[op::CALL_GETTER_OF_SLOT] = call_getter as *const ();
    slots[op::CALL_SETTER_OF_SLOT] = call_setter as *const ();
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        cell::Words,
        entry::{callbacks, objects, tests::fixture},
        string::FlatString,
    };
    use redjs::webapi::util::enc_i32;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn leaf_probes_never_run_accessors_and_slot_calls_keep_this() {
        fixture(
            r#"(){
            const base={n:0,get x(){this.n++;return this.n;},set x(v:number){this.n=v;}};
            return base;
        }"#,
            |m, f| {
                // SAFETY: this fixture creates a record with accessors in this image.
                let base = unsafe { m.call(f, &[]) }.unwrap();
                let uid = FlatString::new(Header::string(), "n");
                let receiver = base.bits;
                m.collect(true);
                // SAFETY: m stays pinned while the context is active.
                unsafe { m.context() };
                callbacks::with_frame(&mut m.vm, |c| {
                    let key = c.layout.intern(&c.image, "x")?;
                    let child = c.new_object(receiver)?;
                    let [get, set] = descriptors::accessor(c, receiver, key).unwrap();
                    let mut pair = Words::new(3);
                    pair[0] = Header::getter_setter().bits();
                    pair[1] = get;
                    pair[2] = set;
                    let pair = c.vm.alloc_native(NativeCell::Object(pair))?;
                    // SAFETY: the frame roots the receiver and accessor pair. uid owns the identifier.
                    unsafe {
                        assert_eq!(
                            c.run_native(|p| before_loop::<{ op::READ_BEFORE_LOOP }>(
                                p.cast(),
                                child,
                                key
                            ))?,
                            0
                        );
                        assert_eq!(
                            c.run_native(|p| before_loop::<{ op::HAS_BEFORE_LOOP }>(
                                p.cast(),
                                child,
                                key
                            ))?,
                            enc_bool(true)
                        );
                        assert_eq!(
                            c.run_native(|p| before_loop::<{ op::GETTER_BEFORE_LOOP }>(
                                p.cast(),
                                child,
                                key
                            ))?,
                            get
                        );
                        assert_eq!(
                            c.run_native(|p| before_loop::<{ op::SETTER_BEFORE_LOOP }>(
                                p.cast(),
                                child,
                                key
                            ))?,
                            set
                        );
                        assert_eq!(
                            c.run_native(|p| generic(
                                p.cast(),
                                receiver,
                                uid.implementation() as *const u8
                            ))?,
                            enc_i32(0)
                        );
                        assert_eq!(
                            c.run_native(|p| get_own_property(p.cast(), child, key).value)?,
                            UNDEF
                        );
                        assert_eq!(
                            c.run_native(|p| get_own_property(p.cast(), receiver, key).value)?,
                            enc_i32(1)
                        );
                        c.run_native(|p| {
                            call_setter(p.cast(), child, pair.bits, enc_i32(9), put_mode::STRICT, 0)
                        })?;
                        assert_eq!(
                            c.run_native(|p| call_getter(p.cast(), child, pair.bits, 0).value)?,
                            enc_i32(10)
                        );
                        let n = c.layout.intern(&c.image, "n")?;
                        assert_eq!(objects::get(c, receiver, n)?, Some(enc_i32(1)));
                    }
                    Ok(())
                })
                .unwrap()
            },
        );
    }
}
