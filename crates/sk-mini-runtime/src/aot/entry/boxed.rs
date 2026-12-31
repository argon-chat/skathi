use super::{
    numbers, operations::calls, Calls, Header, NativeCell, OperationResult, RuntimeTable,
    ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::{class, js, op, ty};
use crate::aot::{cell::Words, string::FlatString};
use redjs::webapi::util::{dec_f64, enc_i32, FALSE, NULL, TRUE};
use std::collections::BTreeSet;

pub(super) fn primitive(c: &Calls<'_>, value: u64) -> u64 {
    match c.vm.native_cell(value) {
        Some(NativeCell::Boxed(o)) => o[2],
        _ => value,
    }
}

pub(super) fn tag(c: &Calls<'_>, value: u64) -> &'static str {
    match c.vm.native_cell(value) {
        Some(NativeCell::BigInt(_)) => "BigInt",
        Some(NativeCell::Symbol(_)) => "Symbol",
        Some(NativeCell::String(_)) => "String",
        _ if matches!(value, TRUE | FALSE) => "Boolean",
        _ => "Number",
    }
}

pub(super) fn object(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
    let mut wide = BTreeSet::new();
    let (class, kind, prototype) = match c.vm.native_cell(value) {
        Some(NativeCell::String(s)) => {
            if let Some(units) = s.wide() {
                wide.extend(units.iter().copied().filter(|&u| u > 255));
            }
            (class::STRING, ty::STRING_OBJECT, js::STRING_PROTOTYPE)
        }
        Some(NativeCell::Symbol(_)) => (class::SYMBOL, ty::OBJECT, js::SYMBOL_PROTOTYPE),
        Some(NativeCell::BigInt(_)) => (class::BIG_INT, ty::OBJECT, super::bigint::PROTO),
        Some(_) => return Ok(value),
        None if matches!(value, TRUE | FALSE) => {
            (class::BOOLEAN, ty::BOOLEAN_OBJECT, js::BOOLEAN_PROTOTYPE)
        }
        None if dec_f64(value).is_some() => {
            (class::NUMBER, ty::NUMBER_OBJECT, js::NUMBER_PROTOTYPE)
        }
        _ => return Err("Cannot convert null or undefined to an object.".into()),
    };
    let header = c.layout.object(Some(class), vec![], &[])?[0];
    let mut words = Words::new(3 + 2 * wide.len());
    words[0] = Header::with_kind(header, kind);
    words[2] = value;
    // The GC traces the suffix as boxed values. Keep one sorted pair per distinct wide unit.
    for (pair, unit) in words[3..].chunks_exact_mut(2).zip(wide) {
        pair[0] = enc_i32(i32::from(unit));
        pair[1] = c.vm.alloc_image_cell(NativeCell::string16(&[unit]))?;
    }
    let bits = c.vm.alloc_native(NativeCell::Boxed(words))?.bits;
    c.vm.native_cells
        .prototypes
        .insert(bits, c.bindings.intrinsics[&prototype].bits);
    Ok(bits)
}

pub(super) fn string<'a>(c: &'a Calls<'_>, o: &Words) -> Option<&'a FlatString> {
    let NativeCell::String(s) = c.vm.native_cell(o[2])? else {
        return None;
    };
    Some(s)
}

pub(super) fn character(c: &Calls<'_>, o: &Words, unit: u16) -> u64 {
    if unit <= 255 {
        c.constants.characters[unit as usize]
    } else {
        let pairs = o[3..].as_chunks::<2>().0;
        let i = pairs
            .binary_search_by_key(&enc_i32(i32::from(unit)), |pair| pair[0])
            .expect("Missing boxed string character");
        pairs[i][1]
    }
}

pub(super) fn own(c: &Calls<'_>, base: u64, key: u32) -> Option<(u64, u8)> {
    let NativeCell::Boxed(o) = c.vm.native_cell(base)? else {
        return None;
    };
    let s = string(c, o)?;
    let name = c.layout.name(&c.image, key)?;
    if name == "length" {
        return Some((enc_i32(s.len() as i32), 0));
    }
    let i = name.parse::<usize>().ok()?;
    if name != i.to_string() {
        return None;
    }
    Some((character(c, o, s.unit(i)?), 2))
}

struct Boolean;
#[skathi_macros::aot_class(Boolean)]
impl Boolean {
    #[call]
    fn convert(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        Ok(redjs::webapi::util::enc_bool(
            c.truthy(args.first().copied().unwrap_or(UNDEF)),
        ))
    }
    #[constructor]
    fn construct(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let value = Self::convert(c, args)?;
        object(c, value)
    }
    #[method(toString, valueOf)]
    fn boolean(c: &mut Calls<'_>, id: u32, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        let value = if receiver == c.bindings.intrinsics[&js::BOOLEAN_PROTOTYPE].bits {
            FALSE
        } else {
            primitive(c, receiver)
        };
        if !matches!(value, TRUE | FALSE) {
            return Err("Boolean method requires a boolean receiver.".into());
        }
        if id == js::BOOLEAN_PROTO_VALUE_OF {
            return Ok(value);
        }
        Ok(c.vm
            .alloc_native(NativeCell::string(if value == TRUE {
                "true"
            } else {
                "false"
            }))?
            .bits)
    }
}

type Ptr = *const *const RuntimeTable;

#[skathi_macros::aot_fn]
unsafe fn to_object(p: Ptr, value: u64, _message: u32) -> OperationResult {
    // SAFETY: the stub keeps the operand live through object allocation.
    let c = unsafe { calls(p) };
    let value = object(c, value).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn to_this(p: Ptr, value: u64) -> u64 {
    // SAFETY: the current instance owns the global object and any boxed receiver.
    let c = unsafe { calls(p) };
    if matches!(value, NULL | UNDEF) {
        c.globals.object.bits
    } else {
        object(c, value).unwrap_or_else(|e| c.fail(e))
    }
}

#[skathi_macros::aot_fn]
unsafe fn new_string(p: Ptr, value: u64) -> u64 {
    // SAFETY: NewStringObject supplies a live primitive string.
    let c = unsafe { calls(p) };
    object(c, value).unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn to_tag(p: Ptr, value: u64) -> OperationResult {
    // SAFETY: the caller keeps the receiver live through symbol lookup.
    let c = unsafe { calls(p) };
    let value = c.object_tag(value).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn to_key(p: Ptr, value: u64) -> OperationResult {
    // SAFETY: the caller roots the operand through property-key conversion.
    let c = unsafe { calls(p) };
    let value = numbers::primitive(c, value, "string")
        .and_then(|v| {
            if matches!(c.vm.native_cell(v), Some(NativeCell::Symbol(_))) {
                Ok(v)
            } else {
                super::concat::convert(c, Some(v))
            }
        })
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::TO_KEY] = to_key as *const ();
    slots[op::TO_OBJECT] = to_object as *const ();
    slots[op::TO_THIS] = to_this as *const ();
    slots[op::NEW_STRING_OBJECT] = new_string as *const ();
    slots[op::OBJECT_TO_STRING_OF_ANY_VALUE] = to_tag as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{entry::tests::fixture, Value};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn wide_characters_follow_the_boxed_string_lifetime() {
        fixture(
            r#"(s) {
                if (typeof s === "string") return new String(s);
                if (Object.values(s).join("") !== s.valueOf()) throw "Lost UTF-16 units";
                return s[0];
            }"#,
            |m, f| {
                let text = m.string("Ж🤔Жa").unwrap();
                // SAFETY: the entry boxes a string owned by this instance.
                let boxed = unsafe { m.call(f, &[text]) }.unwrap();
                m.collect(false);
                m.collect(true);
                // SAFETY: the same instance owns both the function and the wrapper.
                let first = unsafe { m.call(f, &[boxed]) }.unwrap();
                m.collect(true);
                assert_eq!(m.text(&first).unwrap(), "Ж");
                let bits = first.bits;
                drop(first);
                m.collect(true);
                assert!(m.vm.native_cell(bits).is_none());
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_wrappers_accept_primitive_methods_and_retain_values() {
        fixture(
            r#"(x:number) {const n = new Number(x);const b = new Boolean(x); return n.valueOf() === x && n.toFixed(1) === "4.5" && b.valueOf() && b.toString() === "true" && Object.prototype.toString.call(n) === "[object Number]";}"#,
            |m, f| {
                // SAFETY: the entry constructs wrappers from a finite numeric value.
                let value = unsafe { m.call(f, &[Value::number(4.5)]) }.unwrap();
                assert_eq!(value.bits, TRUE);
            },
        );
        fixture(
            r#"(s:string) {const a = new String(s); return a.valueOf() === s && a.length === 4 && a[0] === "Ж" && a[3] === "x" && Object.keys(a).join() === "0,1,2,3";}"#,
            |m, f| {
                let s = m.string("Ж🤔x").unwrap();
                // SAFETY: the receiver is a boxed string and the indices are UTF-16 offsets.
                let value = unsafe { m.call(f, &[s]) }.unwrap();
                assert_eq!(value.bits, TRUE);
            },
        );
        fixture(
            r#"(s:string) {const n=BigInt(s), x=Object(n), sym=Symbol(s);return x.valueOf() === n && x.toString() === s && Object(sym).valueOf() === sym;}"#,
            |m, f| {
                let s = m.string("-98765432109876543210").unwrap();
                // SAFETY: the entry invokes valueOf on wrappers of two primitive cell types.
                let value = unsafe { m.call(f, &[s]) }.unwrap();
                assert_eq!(value.bits, TRUE);
            },
        );
    }
}
