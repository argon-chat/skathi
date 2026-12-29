use super::{
    operations::calls, Calls, Header, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT,
};
use crate::aot::abi::op;
use crate::aot::string::FlatString;
use redjs::webapi::util::{enc_f64, enc_i32};

type InstancePtr = *const *const RuntimeTable;

fn string(c: &mut Calls<'_>, units: Vec<u16>) -> Result<u64, String> {
    let text = FlatString::from_utf16(Header::string(), units.into_iter());
    Ok(c.vm.alloc_native(NativeCell::String(text))?.bits)
}

fn concat(c: &mut Calls<'_>, parts: &[u64]) -> OperationResult {
    let mut units = Vec::new();
    let result = parts.iter().try_for_each(|&v| {
        if v == 0 {
            return Ok(());
        }
        units.extend(c.primitive_units(v)?);
        if units.len() > i32::MAX as usize {
            return Err("AOT string length exceeds the limit.".into());
        }
        Ok(())
    });
    let value = result
        .and_then(|()| string(c, units))
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn pair(p: InstancePtr, a: u64, b: u64) -> OperationResult {
    // SAFETY: the stub holds two boxed strings.
    concat(unsafe { calls(p) }, &[a, b])
}

unsafe extern "sysv64" fn three<const MASK: u32>(
    p: InstancePtr,
    a: u64,
    b: u64,
    d: u64,
) -> OperationResult {
    let mut parts = [a, b, d];
    for (i, v) in parts.iter_mut().enumerate() {
        if MASK & (1 << i) != 0 {
            *v = enc_i32(*v as i32);
        }
    }
    // SAFETY: only the operands selected by the operation's mask are unboxed int32s.
    concat(unsafe { calls(p) }, &parts)
}

unsafe extern "sysv64" fn many<const PAIR: bool>(
    p: InstancePtr,
    count: u32,
    parts: *const u64,
) -> OperationResult {
    // SAFETY: the active frame spills the given number of arguments (always two for the pair form).
    let c = unsafe { calls(p) };
    match unsafe { super::arrays::arguments(if PAIR { 2 } else { count }, parts) } {
        Ok(values) => concat(c, values),
        Err(e) => OperationResult {
            value: c.fail(e),
            exception: 0,
        },
    }
}

unsafe extern "sysv64" fn to_string(p: InstancePtr, v: u64) -> OperationResult {
    // SAFETY: the current frame keeps the boxed operand alive.
    concat(unsafe { calls(p) }, &[v])
}

unsafe extern "sysv64" fn integer(p: InstancePtr, v: i64) -> u64 {
    // SAFETY: IntToString passes the signed integer in the second register.
    concat(unsafe { calls(p) }, &[enc_f64(v as f64)]).value
}

unsafe extern "sysv64" fn double(p: InstancePtr, v: f64) -> u64 {
    // SAFETY: DoubleToString supplies the unboxed double in xmm0.
    concat(unsafe { calls(p) }, &[enc_f64(v)]).value
}

unsafe extern "sysv64" fn units(p: InstancePtr, bits: u64, count: u32) -> u64 {
    // SAFETY: the packed value contains at most four UTF-16 code units.
    let c = unsafe { calls(p) };
    if count > 4 {
        return c.fail("Too many packed AOT characters.".into());
    }
    string(c, (0..count).map(|i| (bits >> (16 * i)) as u16).collect()).unwrap_or_else(|e| c.fail(e))
}

unsafe extern "sysv64" fn character(p: InstancePtr, bits: u32) -> u64 {
    // SAFETY: one UTF-16 unit is the low word of the packed form.
    unsafe { units(p, bits.into(), 1) }
}

pub(super) fn convert(c: &mut Calls<'_>, value: Option<u64>) -> Result<u64, String> {
    let Some(value) = value else {
        return string(c, vec![]);
    };
    let primitive = match c.vm.native_cell(value) {
        Some(NativeCell::String(_)) => return Ok(value),
        Some(NativeCell::Symbol(s)) => return Ok(s[3]),
        None => value,
        Some(_) => {
            let mut answer = None;
            for name in ["toString", "valueOf"] {
                let key = c.layout.intern(&c.image, name)?;
                if let Some(method) = super::objects::get(c, value, key)?
                    && c.callable(method)
                {
                    let result = c.host_call(method, value, &[])?;
                    match c.vm.native_cell(result) {
                        Some(NativeCell::String(_)) => return Ok(result),
                        None => {
                            answer = Some(result);
                            break;
                        }
                        _ => {}
                    }
                }
            }
            answer.ok_or("Cannot convert this AOT object to a primitive string.")?
        }
    };
    string(c, c.primitive_units(primitive)?)
}

unsafe extern "sysv64" fn any_string(p: InstancePtr, v: u64) -> OperationResult {
    // SAFETY: the stub holds the value through any user-defined conversion.
    let c = unsafe { calls(p) };
    let value = convert(c, Some(v)).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::CONCAT] = pair as *const ();
    slots[op::CONCAT_THREE] = three::<0> as *const ();
    slots[op::CONCATENATE_STRINGS_AND_INTEGER] = three::<4> as *const ();
    slots[op::CONCATENATE_INTEGER] = three::<2> as *const ();
    slots[op::CONCATENATE_INTEGERS_AROUND_STRING] = three::<5> as *const ();
    slots[op::INT_TO_STRING] = integer as *const ();
    slots[op::DOUBLE_TO_STRING] = double as *const ();
    slots[op::CHAR_TO_STRING] = character as *const ();
    slots[op::STRING_OF_CODE_UNITS] = units as *const ();
    slots[op::CONCATENATE_PAIR] = many::<true> as *const ();
    slots[op::CONCATENATE] = many::<false> as *const ();
    slots[op::TO_STRING] = to_string as *const ();
    slots[op::STRING_OF_ANY_VALUE] = any_string as *const ();
    slots[op::CONCATENATE_VALUES] = many::<false> as *const ();
}

#[cfg(test)]
mod tests {
    use crate::aot::{entry::tests::fixture, Value};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn concatenation_respects_utf16_and_numeric_values() {
        fixture(
            "(a:string,b:string,n:number){return a.toLowerCase()+b+n;}",
            |m, f| {
                let a = m.string("ТЕСТ").unwrap();
                let b = m.string(" 🦀 ").unwrap();
                // SAFETY: the image converts a number and two flat strings.
                let result = unsafe { m.call(f, &[a, b, Value::number(-42.)]) }.unwrap();
                m.collect(true);
                assert_eq!(m.text(&result).unwrap(), "тест 🦀 -42");
            },
        );
    }
}
