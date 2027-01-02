use super::super::operations::active_calls;
use super::{
    calls, descriptors, own, parent, proxy, Calls, Header, InstancePtr, NativeCell, Slot,
    ENTRY_COUNT,
};
use crate::aot::abi::{js, op, ty};
use redjs::webapi::util::NULL;

fn key(c: &mut Calls<'_>, value: u64) -> Option<u32> {
    match c.vm.native_cell(value)? {
        NativeCell::Symbol(s) => Some(s[9] as u32),
        NativeCell::String(s) => {
            let name = s.try_text()?;
            if name == "__proto__"
                || name
                    .parse::<u32>()
                    .is_ok_and(|n| n != u32::MAX && n.to_string() == name)
            {
                return None;
            }
            c.layout.lookup(&c.image, &name)
        }
        _ => None,
    }
}

fn data(c: &Calls<'_>, base: u64, key: u32) -> Option<u64> {
    let value = own(c, base, key).ok()??;
    descriptors::accessor_for(c, base, key, value)
        .is_none()
        .then_some(value)
}

fn address(c: &mut Calls<'_>, base: u64, key: u32, fields_only: bool) -> Option<u64> {
    if !matches!(
        descriptors::write_mode(c, base, key),
        Ok(descriptors::Write::Store)
    ) {
        return None;
    }
    let NativeCell::Object(o) = c.vm.native_cell(base)? else {
        return None;
    };
    // A cached store writes an entire JSValue, never a compressed or packed slot.
    let index = match Header::kind(o[0]) {
        ty::FINAL_OBJECT if !fields_only => c.layout.slot(o[0] as u32, key)?,
        ty::COMPILED_OBJECT if o[1] & super::access::FIELD_OUTSIDE_SLOT == 0 => {
            Slot::find(&c.image, o, key).ok()??.boxed_word()?
        }
        _ => return None,
    };
    if *o.get(index)? == 0 {
        return None;
    }
    Some(o.address() + (index * 8) as u64)
}

#[skathi_macros::aot_fn]
unsafe fn by_key(base: u64, property: u64, fields_only: u32) -> u64 {
    // SAFETY: this leaf runs within the current image's synchronous entry.
    let c = unsafe { active_calls() };
    let Some(k) = key(c, property) else { return 0 };
    if fields_only != 0
        && !matches!(c.vm.native_cell(base),Some(NativeCell::Object(o)) if Slot::find(&c.image,o,k).ok().flatten().is_some())
    {
        return 0;
    }
    data(c, base, k).unwrap_or(0)
}

#[skathi_macros::aot_fn]
unsafe fn under_key(base: u64, property: u64) -> u64 {
    // SAFETY: the stub keeps the object and string rooted.
    let c = unsafe { active_calls() };
    if !matches!(c.vm.native_cell(base),Some(NativeCell::Object(o)) if Header::kind(o[0])==ty::FINAL_OBJECT)
        || !matches!(c.vm.native_cell(property), Some(NativeCell::String(_)))
    {
        return 0;
    }
    key(c, property).and_then(|k| data(c, base, k)).unwrap_or(0)
}

#[skathi_macros::aot_fn]
unsafe fn keyed_address(
    base: u64,
    property: u64,
    fields_only: u32,
    _fits: u32,
    _holders: u32,
) -> u64 {
    // SAFETY: returns a stable, inline address or a miss. The caller emits the barrier.
    let c = unsafe { active_calls() };
    key(c, property)
        .and_then(|k| address(c, base, k, fields_only != 0))
        .unwrap_or(0)
}

#[skathi_macros::aot_fn]
unsafe fn named_address(p: InstancePtr, base: u64, key: u32, lookup: u32, _cache: usize) -> u64 {
    const FINDS_AGAIN: u32 = 2;
    // SAFETY: the image retains the receiver through the immediately following store.
    let c = unsafe { calls(p) };
    if let Some(ptr) = address(c, base, key, false) {
        return ptr;
    }
    if lookup == FINDS_AGAIN {
        if let Some(value) =
            c.vm.native_cells
                .members
                .get_mut(&base)
                .and_then(|m| m.get_mut(&key))
        {
            return std::ptr::from_mut(value) as u64;
        }
        c.fail("A previously located AOT property is no longer writable.".into());
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn moved(p: InstancePtr, base: u64, key: u32) -> u64 {
    // SAFETY: the static field belongs to the active image.
    let c = unsafe { calls(p) };
    data(c, base, key).unwrap_or_else(|| c.fail("Missing relocated static field.".into()))
}

#[skathi_macros::aot_fn]
unsafe fn barrier(base: u64) {
    // SAFETY: this leaf follows the direct store to the live receiver.
    unsafe { active_calls() }.vm.native_store(base);
}

#[skathi_macros::aot_fn]
unsafe fn default_has_instance(mut base: u64) -> usize {
    // SAFETY: no user code may run during this probe.
    let c = unsafe { active_calls() };
    let Some(NativeCell::Symbol(sym)) =
        c.vm.native_cell(c.bindings.intrinsics[&js::SYMBOL_HAS_INSTANCE].bits)
    else {
        return 0;
    };
    let k = sym[9] as u32;
    let callable = c.callable(base);
    for _ in 0..256 {
        if proxy::of(c, base).is_some() {
            return 0;
        }
        match own(c, base, k) {
            Ok(None) => {}
            Ok(Some(_)) | Err(_) => return 0,
        }
        base = parent(c, base);
        if base == NULL {
            return usize::from(callable);
        }
    }
    0
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::OWN_VALUE_UNDER_KEY_OR_EMPTY] = under_key as *const ();
    slots[op::OWN_VALUE_BY_KEY_OR_EMPTY] = by_key as *const ();
    slots[op::OWN_NAMED_PROPERTY_ADDRESS] = named_address as *const ();
    slots[op::OWN_PROPERTY_ADDRESS] = keyed_address as *const ();
    slots[op::MOVED_STATIC_FIELD] = moved as *const ();
    slots[op::BARRIER_AFTER_KEYED_STORE] = barrier as *const ();
    slots[op::HAS_DEFAULT_HAS_INSTANCE] = default_has_instance as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        entry::{callbacks, tests::fixture},
        Value,
    };
    use redjs::webapi::util::enc_i32;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn keyed_stores_trace_the_replacement_and_respect_frozen_descriptors() {
        fixture("(o:{x:unknown}){return o.x;}", |m, f| {
            let obj = m.object(&[("x", Value::number(1.))]).unwrap();
            let name = m.string("x").unwrap();
            let replacement = m.string("kept").unwrap();
            // SAFETY: the owner stays pinned throughout these synchronous lookups and calls.
            unsafe { m.context() };
            callbacks::with_frame(&mut m.vm, |c| {
                let key = c.layout.key(&c.image, "x")?;
                // SAFETY: these are the same entry points and live operands used by image code.
                c.run_native(|p| unsafe {
                    let p = p.cast();
                    assert_eq!(under_key(obj.bits, name.bits), enc_i32(1));
                    let ptr = keyed_address(obj.bits, name.bits, 0, 0, 0);
                    assert_ne!(ptr, 0);
                    assert_eq!(ptr, named_address(p, obj.bits, key, 0, 0));
                    (ptr as *mut u64).write(replacement.bits);
                    barrier(obj.bits);
                    assert_eq!(by_key(obj.bits, name.bits, 0), replacement.bits);
                    assert_eq!(moved(p, obj.bits, key), replacement.bits);
                    0
                })?;
                descriptors::freeze(c, &[obj.bits])?;
                // SAFETY: a frozen receiver must never expose an address for a new store.
                c.run_native(|_| unsafe {
                    assert_eq!(keyed_address(obj.bits, name.bits, 0, 0, 0), 0);
                    0
                })?;
                Ok(())
            })
            .unwrap();
            drop(replacement);
            m.collect(true);
            // SAFETY: the compiled fixture only reads x on this rooted receiver.
            let result = unsafe { m.call(f, &[obj]) }.unwrap();
            assert_eq!(m.text(&result).unwrap(), "kept");
        });
    }
}
