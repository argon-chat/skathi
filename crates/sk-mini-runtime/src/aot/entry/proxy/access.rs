use super::super::{
    descriptors, objects, operations::calls, Calls, OperationResult, RuntimeTable, ENTRY_COUNT,
    UNDEF,
};
use crate::aot::abi::op;
use redjs::webapi::util::NULL;

type InstancePtr = *const *const RuntimeTable;

// ProxyAccessWords is spilled by the image before a trap call.
#[repr(C)]
#[derive(Clone, Copy)]
struct Access {
    proxy: u64,
    name: u64,
    target: u64,
    handler: u64,
    stored: u64,
    strict_or_slot: u64,
}

pub(super) fn protected(c: &Calls<'_>, target: u64, key: u32) -> Result<bool, String> {
    Ok(
        (!descriptors::configurable(c, target, key) || !descriptors::extensible(c, target))
            && objects::own(c, target, key)?.is_some(),
    )
}

pub(super) fn validate_get(
    c: &Calls<'_>,
    target: u64,
    key: u32,
    answer: u64,
) -> Result<u64, String> {
    if !descriptors::configurable(c, target, key)
        && let Some(value) = objects::own(c, target, key)?
    {
        let valid = if let Some([get, _]) = descriptors::accessor(c, target, key) {
            get != UNDEF || answer == UNDEF
        } else {
            !matches!(
                descriptors::write_mode(c, target, key)?,
                descriptors::Write::Blocked
            ) || c.equal(value, answer, true)
        };
        if !valid {
            return Err("Proxy get trap contradicts a non-configurable property.".into());
        }
    }
    Ok(answer)
}

pub(super) fn validate_has(
    c: &Calls<'_>,
    target: u64,
    key: u32,
    answer: u64,
) -> Result<bool, String> {
    let present = c.truthy(answer);
    if !present && protected(c, target, key)? {
        return Err("Proxy has trap hid a protected own property.".into());
    }
    Ok(present)
}

pub(super) fn validate_set(
    c: &Calls<'_>,
    target: u64,
    key: u32,
    value: u64,
    answer: u64,
) -> Result<bool, String> {
    let ok = c.truthy(answer);
    if ok
        && !descriptors::configurable(c, target, key)
        && let Some(previous) = objects::own(c, target, key)?
        && matches!(
            descriptors::write_mode(c, target, key)?,
            descriptors::Write::Blocked
        )
        && (descriptors::accessor(c, target, key).is_some() || !c.equal(value, previous, true))
    {
        return Err("Proxy set trap contradicts a non-configurable property.".into());
    }
    Ok(ok)
}

fn finish_set(ok: bool, strict: bool) -> Result<u64, String> {
    if !ok && strict {
        return Err("Proxy set trap rejected the assignment.".into());
    }
    Ok(0)
}

impl Access {
    fn perform(self, c: &mut Calls<'_>, operation: usize, operand: u64) -> Result<u64, String> {
        let missing = matches!(operand, NULL | UNDEF);
        const LOCATION_SHIFT: u32 = 48;
        let location = (self.strict_or_slot >> LOCATION_SHIFT) as u32;
        let key = if operation == op::GET_WITH_PROXY_TRAP && missing && location != 0 {
            location
        } else {
            descriptors::property_key(c, self.name)?
        };
        match operation {
            op::GET_WITH_PROXY_TRAP if missing => {
                Ok(objects::resolve(c, self.target, key, true, self.proxy)?.unwrap_or(UNDEF))
            }
            op::HAS_WITH_PROXY_TRAP if missing => objects::has(c, self.target, key).map(u64::from),
            op::SET_WITH_PROXY_TRAP if missing => {
                let ok = objects::set(c, self.target, key, self.stored, self.proxy)?;
                finish_set(ok, self.strict_or_slot != 0)
            }
            op::GET_WITH_PROXY_TRAP | op::VALIDATE_ANSWER_OF_PROXY_TRAP => {
                let result = if operation == op::GET_WITH_PROXY_TRAP {
                    c.host_call(operand, self.handler, &[self.target, self.name, self.proxy])?
                } else {
                    operand
                };
                validate_get(c, self.target, key, result)
            }
            op::HAS_WITH_PROXY_TRAP | op::FINISH_HAS_THROUGH_PROXY => {
                let result = if operation == op::HAS_WITH_PROXY_TRAP {
                    c.host_call(operand, self.handler, &[self.target, self.name])?
                } else {
                    operand
                };
                validate_has(c, self.target, key, result).map(u64::from)
            }
            op::SET_WITH_PROXY_TRAP | op::FINISH_SET_THROUGH_PROXY => {
                let result = if operation == op::SET_WITH_PROXY_TRAP {
                    c.host_call(
                        operand,
                        self.handler,
                        &[self.target, self.name, self.stored, self.proxy],
                    )?
                } else {
                    operand
                };
                let ok = validate_set(c, self.target, key, self.stored, result)?;
                finish_set(ok, self.strict_or_slot != 0)
            }
            _ => unreachable!(),
        }
    }
}

unsafe extern "sysv64" fn access<const OP: usize>(
    p: InstancePtr,
    words: *const Access,
    operand: u64,
) -> OperationResult {
    // SAFETY: the calling stub roots all six words and the operand until the operation returns.
    let (c, access) = unsafe { (calls(p), words.read_unaligned()) };
    let value = access.perform(c, OP, operand).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn finish(
    p: InstancePtr,
    target: u64,
    answer: u64,
    stored: u64,
    name: u64,
    strict: u32,
) -> u64 {
    // SAFETY: the proxy slow path owns all boxed operands for the duration of this call.
    let c = unsafe { calls(p) };
    let result = descriptors::property_key(c, name).and_then(|key| {
        if stored == 0 {
            validate_get(c, target, key, answer).map(|_| 0)
        } else {
            finish_set(validate_set(c, target, key, stored, answer)?, strict != 0)
        }
    });
    result.unwrap_or_else(|e| {
        c.fail(e);
        0
    })
}

pub(in crate::aot::entry) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    macro_rules! bind { ($($op:ident),*)=>{$(slots[op::$op]=access::<{op::$op}> as *const ();)*}; }
    bind!(
        GET_WITH_PROXY_TRAP,
        VALIDATE_ANSWER_OF_PROXY_TRAP,
        HAS_WITH_PROXY_TRAP,
        FINISH_HAS_THROUGH_PROXY,
        SET_WITH_PROXY_TRAP,
        FINISH_SET_THROUGH_PROXY
    );
    slots[op::FINISH_ACCESS_THROUGH_PROXY] = finish as *const ();
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::{callbacks, proxy, tests::fixture};
    use redjs::webapi::util::{enc_i32, FALSE, TRUE};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn proxy_abi_runs_each_trap_once_and_checks_the_supplied_result() {
        fixture(
            r#"(){
            const target={x:4};
            return new Proxy(target,{
                get(t,k,r){return t[k]+1;},
                has(t,k){return k==="x";},
                set(t,k,v,r){ t[k]=v+2; return true; }
            });
        }"#,
            |m, f| {
                // SAFETY: the fixture creates a rooted proxy in this instance.
                let value = unsafe { m.call(f, &[]) }.unwrap();
                let key = m.string("x").unwrap();
                m.collect(true);
                // SAFETY: m remains pinned for all callbacks.
                unsafe { m.context() };
                callbacks::with_frame(&mut m.vm, |c| {
                    let proxy = proxy::of(c, value.bits).unwrap();
                    let words = Access {
                        proxy: value.bits,
                        name: key.bits,
                        target: proxy.target,
                        handler: proxy.handler,
                        stored: enc_i32(7),
                        strict_or_slot: 1,
                    };
                    let get = proxy.method(c, "get")?.unwrap();
                    let set = proxy.method(c, "set")?.unwrap();
                    let has = proxy.method(c, "has")?.unwrap();
                    // SAFETY: words and every cell it references remain live throughout each operation.
                    unsafe {
                        assert_eq!(
                            c.run_native(|p| access::<{ op::GET_WITH_PROXY_TRAP }>(
                                p.cast(),
                                &words,
                                get
                            )
                            .value)?,
                            enc_i32(5)
                        );
                        assert_eq!(
                            c.run_native(|p| access::<{ op::HAS_WITH_PROXY_TRAP }>(
                                p.cast(),
                                &words,
                                has
                            )
                            .value)?,
                            1
                        );
                        c.run_native(|p| {
                            access::<{ op::SET_WITH_PROXY_TRAP }>(p.cast(), &words, set).value
                        })?;
                        assert_eq!(
                            c.run_native(|p| access::<{ op::GET_WITH_PROXY_TRAP }>(
                                p.cast(),
                                &words,
                                UNDEF
                            )
                            .value)?,
                            enc_i32(9)
                        );
                        assert!(c
                            .run_native(|p| access::<{ op::FINISH_SET_THROUGH_PROXY }>(
                                p.cast(),
                                &words,
                                FALSE
                            )
                            .value)
                            .is_err());
                        descriptors::integrity(
                            c,
                            crate::aot::abi::js::OBJECT_FREEZE,
                            proxy.target,
                        )?;
                        assert!(c
                            .run_native(|p| access::<{ op::FINISH_HAS_THROUGH_PROXY }>(
                                p.cast(),
                                &words,
                                FALSE
                            )
                            .value)
                            .is_err());
                        assert!(c
                            .run_native(|p| access::<{ op::VALIDATE_ANSWER_OF_PROXY_TRAP }>(
                                p.cast(),
                                &words,
                                enc_i32(1)
                            )
                            .value)
                            .is_err());
                        assert!(c
                            .run_native(|p| finish(
                                p.cast(),
                                proxy.target,
                                TRUE,
                                enc_i32(1),
                                key.bits,
                                1
                            ))
                            .is_err());
                        c.run_native(|p| {
                            finish(p.cast(), proxy.target, enc_i32(9), 0, key.bits, 1)
                        })?;
                    }
                    Ok(())
                })
                .unwrap()
            },
        );
    }
}
