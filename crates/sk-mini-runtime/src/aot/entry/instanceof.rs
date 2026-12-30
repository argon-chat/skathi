use super::{
    objects, operations::calls, Calls, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT,
};
use crate::aot::abi::js;
use crate::aot::abi::op;
use redjs::webapi::util::{NULL, UNDEF};

type InstancePtr = *const *const RuntimeTable;

pub(super) fn inherits(c: &Calls<'_>, value: u64, prototype: u64) -> bool {
    if matches!(
        c.vm.native_cell(value),
        None | Some(NativeCell::String(_) | NativeCell::Symbol(_) | NativeCell::BigInt(_))
    ) {
        return false;
    }
    let mut value = value;
    for _ in 0..256 {
        value = objects::parent(c, value);
        if value == NULL {
            return false;
        }
        if value == prototype {
            return true;
        }
    }
    false
}

pub(super) fn ordinary(c: &mut Calls<'_>, constructor: u64, value: u64) -> Result<bool, String> {
    if !c.callable(constructor)
        || matches!(
            c.vm.native_cell(value),
            None | Some(NativeCell::String(_) | NativeCell::Symbol(_) | NativeCell::BigInt(_))
        )
    {
        return Ok(false);
    }
    if let Some(NativeCell::Bound(o)) = c.vm.native_cell(constructor) {
        return ordinary(c, o[4], value);
    }
    let key = c.layout.intern(&c.image, "prototype")?;
    let proto = objects::get(c, constructor, key)?.ok_or("Missing constructor prototype.")?;
    if !super::numbers::is_object(c, proto) {
        return Err("The constructor prototype must be an object.".into());
    }
    Ok(inherits(c, value, proto))
}

fn check(c: &mut Calls<'_>, value: u64, constructor: u64) -> Result<bool, String> {
    let Some(NativeCell::Symbol(s)) =
        c.vm.native_cell(c.bindings.intrinsics[&js::SYMBOL_HAS_INSTANCE].bits)
    else {
        return Err("Missing Symbol.hasInstance.".into());
    };
    let key = s[9] as u32;
    if let Some(method) = objects::get(c, constructor, key)?
        && !matches!(method, NULL | UNDEF)
    {
        let v = c.host_call(method, constructor, &[value])?;
        return Ok(c.truthy(v));
    }
    if !c.callable(constructor) {
        return Err("The right side of instanceof is not callable.".into());
    }
    ordinary(c, constructor, value)
}

#[skathi_macros::aot_fn]
unsafe fn test<const MODE: u8>(p: InstancePtr, a: u64, b: u64) -> OperationResult {
    // SAFETY: the stub holds the value and the constructor or prototype live.
    let c = unsafe { calls(p) };
    let result = match MODE {
        0 => check(c, a, b),
        1 => Ok(inherits(c, a, b)),
        _ => Ok(inherits(c, b, a)),
    };
    let value = result.map(u64::from).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::INSTANCE_OF_AND_CACHE] = test::<0> as *const ();
    slots[op::DEFAULT_HAS_INSTANCE] = test::<1> as *const ();
    slots[op::IS_PROTO_OF] = test::<2> as *const ();
}
