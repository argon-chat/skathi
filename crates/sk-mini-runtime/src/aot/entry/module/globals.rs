use super::super::{
    descriptors, objects, operations::calls, Calls, OperationResult, RuntimeTable, ENTRY_COUNT,
    UNDEF,
};
use crate::aot::abi::{global_step, op};

type InstancePtr = *const *const RuntimeTable;

pub(super) fn missing(c: &mut Calls<'_>, key: u32) -> String {
    let name = c
        .layout
        .name(&c.image, key)
        .unwrap_or_else(|| key.to_string());
    let message = format!("{name} is not defined.");
    super::super::errors::raise(c, crate::aot::abi::builtin::ReferenceError.id, &message);
    message
}

unsafe extern "sysv64" fn get<const TYPEOF: bool>(
    p: InstancePtr,
    key: u32,
    _cache: usize,
) -> OperationResult {
    // SAFETY: the installed instance owns the identifier and globals throughout this lookup.
    let c = unsafe { calls(p) };
    let result = objects::get(c, c.globals.object.bits, key).and_then(|v| match v {
        Some(value) => Ok(value),
        None if TYPEOF => Ok(UNDEF),
        None => Err(missing(c, key)),
    });
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

unsafe extern "sysv64" fn set<const STRICT: bool>(
    p: InstancePtr,
    key: u32,
    _cache: usize,
    value: u64,
) -> u64 {
    // SAFETY: the calling frame keeps the assigned value live across a possible setter.
    let c = unsafe { calls(p) };
    let global = c.globals.object.bits;
    let result = (|| {
        if STRICT && !objects::has(c, global, key)? {
            return Err(missing(c, key));
        }
        objects::assign(c, global, key, value, STRICT)
    })();
    if let Err(e) = result {
        c.fail(e);
    }
    0
}

unsafe extern "sysv64" fn delete(p: InstancePtr, key: u32) -> OperationResult {
    // SAFETY: this operation runs synchronously on the owning instance.
    let c = unsafe { calls(p) };
    let value = objects::delete(c, c.globals.object.bits, key, false)
        .map(u64::from)
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

fn declare(c: &mut Calls<'_>, key: u32, step: u32, function: bool) -> Result<(), String> {
    let global = c.globals.object.bits;
    let present = c.globals.get(key).is_some();
    match step {
        // Module lexical bindings live in image statics, outside the global object.
        global_step::FIND_DUPLICATE => Ok(()),
        global_step::CHECK_PROPERTY | global_step::CREATE => {
            if !present && !descriptors::extensible(c, global) {
                return Err("Cannot declare a variable on a non-extensible global object.".into());
            }
            if function
                && present
                && !descriptors::configurable(c, global, key)
                && !(descriptors::is_enumerable(c, global, key)
                    && matches!(
                        descriptors::write_mode(c, global, key)?,
                        descriptors::Write::Store
                    ))
            {
                return Err("Cannot replace a protected global property with a function.".into());
            }
            if step == global_step::CREATE
                && (!present || function && descriptors::configurable(c, global, key))
            {
                descriptors::define_field(c, global, key, UNDEF)?;
            }
            Ok(())
        }
        _ => Err("Unknown global declaration step.".into()),
    }
}

unsafe extern "sysv64" fn declare_global(
    p: InstancePtr,
    key: u32,
    step: u32,
    function: u32,
) -> u64 {
    // SAFETY: the declaration key belongs to the active image.
    let c = unsafe { calls(p) };
    if let Err(e) = declare(c, key, step, function != 0) {
        c.fail(e);
    }
    0
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::GET_FREE_NAME] = get::<false> as *const ();
    slots[op::GET_FREE_NAME_FOR_TYPE_OF] = get::<true> as *const ();
    slots[op::SET_FREE_NAME] = set::<true> as *const ();
    slots[op::SET_FREE_NAME_SLOPPY] = set::<false> as *const ();
    slots[op::DELETE_FREE_NAME] = delete as *const ();
    slots[op::DECLARE_GLOBAL] = declare_global as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::{callbacks, tests::fixture};
    use redjs::webapi::util::enc_i32;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn free_names_distinguish_typeof_declarations_and_strict_assignment() {
        fixture("(){return 1;}", |m, _| {
            // SAFETY: the fixture remains pinned until all calls have returned.
            unsafe { m.context() };
            callbacks::with_frame(&mut m.vm, |c| {
                let key = c.layout.intern(&c.image, "temporary")?;
                // SAFETY: each call borrows this frame's identifier table and global object.
                unsafe {
                    assert_eq!(
                        c.run_native(|p| get::<true>(p.cast(), key, 0).value)?,
                        UNDEF
                    );
                    assert!(c
                        .run_native(|p| get::<false>(p.cast(), key, 0).value)
                        .is_err());
                    let error = crate::aot::entry::errors::take_exception(c)?;
                    let proto = c.bindings.intrinsics
                        [&crate::aot::abi::builtin::ReferenceError.prototype.unwrap()]
                        .bits;
                    assert_eq!(objects::parent(c, error), proto);
                    assert!(c
                        .run_native(|p| set::<true>(p.cast(), key, 0, enc_i32(1)))
                        .is_err());
                    let error = crate::aot::entry::errors::take_exception(c)?;
                    assert_eq!(objects::parent(c, error), proto);
                    c.run_native(|p| set::<false>(p.cast(), key, 0, enc_i32(2)))?;
                    for step in [
                        global_step::FIND_DUPLICATE,
                        global_step::CHECK_PROPERTY,
                        global_step::CREATE,
                    ] {
                        c.run_native(|p| declare_global(p.cast(), key, step, 0))?;
                    }
                    assert_eq!(
                        c.run_native(|p| get::<false>(p.cast(), key, 0).value)?,
                        enc_i32(2)
                    );
                    c.run_native(|p| set::<true>(p.cast(), key, 0, enc_i32(3)))?;
                    assert_eq!(c.globals.get(key), Some(enc_i32(3)));
                    assert_eq!(c.run_native(|p| delete(p.cast(), key).value)?, 1);
                    assert!(c.globals.get(key).is_none());
                    c.run_native(|p| declare_global(p.cast(), key, global_step::CREATE, 1))?;
                    assert_eq!(c.globals.get(key), Some(UNDEF));
                }
                Ok(())
            })
            .unwrap()
        });
    }
}
