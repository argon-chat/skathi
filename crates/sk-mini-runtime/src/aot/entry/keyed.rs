use super::{
    arrays, objects, operations::calls, Calls, Header, NativeCell, OperationResult, RuntimeTable,
    ENTRY_COUNT,
};
use crate::aot::abi::js;
use crate::aot::abi::op;
use crate::aot::string::FlatString;
use redjs::webapi::util::{dec_f64, enc_bool, enc_i32, NULL, UNDEF};

type InstancePtr = *const *const RuntimeTable;

enum Key {
    Index(usize),
    Length(u64),
    Named(u32),
}

pub(super) fn read_length(c: &Calls<'_>, base: u64) -> Option<u64> {
    length_of(c.vm.native_cell(base)?)
}

pub(super) fn length_of(cell: &NativeCell) -> Option<u64> {
    match cell {
        NativeCell::Array(a) => Some(enc_i32(a.len() as i32)),
        NativeCell::String(s) => Some(enc_i32(s.len() as i32)),
        _ => None,
    }
}

pub(super) fn set_length(c: &mut Calls<'_>, base: u64, value: u64) -> Result<bool, String> {
    if !matches!(c.vm.native_cell(base),Some(NativeCell::Array(a)) if a.length_writable()) {
        return Ok(false);
    }
    let length = super::numbers::coerce(c, value)?;
    if length != length as u32 as f64 {
        return Err("Invalid array length.".into());
    }
    let ok = arrays::mutate(c, base, |a| a.resize(length as usize))?;
    if let Some(NativeCell::Array(a)) = c.vm.native_cell(base)
        && let Some(map) = c.vm.native_cells.accessors.get(&base)
    {
        let removed = map
            .keys()
            .copied()
            .filter(|&key| objects::index(c, key).is_some_and(|i| i >= a.len()))
            .collect::<Vec<_>>();
        if let Some(map) = c.vm.native_cells.accessors.get_mut(&base) {
            for key in removed {
                map.remove(&key);
            }
        }
    }
    Ok(ok)
}

pub(super) fn set_index(
    c: &mut Calls<'_>,
    base: u64,
    index: usize,
    value: u64,
) -> Result<bool, String> {
    if !matches!(c.vm.native_cell(base), Some(NativeCell::Array(a)) if a.can_put(index,value)) {
        return Ok(false);
    }
    if super::descriptors::frozen(c, base) {
        return Err("Cannot write to a frozen AOT array.".into());
    }
    c.vm.array_store(base, index, value).map(|_| true)
}

pub(super) fn delete_index(
    c: &mut Calls<'_>,
    base: u64,
    index: usize,
    strict: bool,
) -> Result<bool, String> {
    let accessor = match c.vm.native_cell(base) {
        Some(NativeCell::Array(a)) if a.accessor(index).is_some() => a.accessor(index),
        Some(NativeCell::Array(a)) if a.element(index).unwrap_or(0) == 0 => return Ok(true),
        _ => None,
    };
    let ok = set_index(c, base, index, 0)?;
    if ok
        && let Some(key) = accessor
        && let Some(map) = c.vm.native_cells.accessors.get_mut(&base)
    {
        map.remove(&key);
    }
    if strict && !ok {
        return Err("Cannot delete a non-configurable array index.".into());
    }
    Ok(ok)
}

fn array_index(s: &FlatString) -> Option<usize> {
    if s.len() == 0 || s.len() > 10 || (s.len() > 1 && s.unit(0) == Some(u16::from(b'0'))) {
        return None;
    }
    let mut index = 0;
    for i in 0..s.len() as usize {
        let digit = s.unit(i)?.checked_sub(u16::from(b'0'))?;
        if digit > 9 {
            return None;
        }
        index = 10 * index + usize::from(digit);
    }
    (index < u32::MAX as usize).then_some(index)
}

fn key(c: &mut Calls<'_>, base: u64, property: u64) -> Result<Key, String> {
    if matches!(base, NULL | UNDEF) {
        return Err("Cannot read a property of null or undefined.".into());
    }
    let property = super::numbers::primitive(c, property, "string")?;
    let length = read_length(c, base);
    if length.is_some() {
        if let Some(NativeCell::String(s)) = c.vm.native_cell(property)
            && let Some(i) = array_index(s)
        {
            return Ok(Key::Index(i));
        }
        if let Some(n) = dec_f64(property)
            && n == n as u32 as f64
            && n < u32::MAX as f64
        {
            return Ok(Key::Index(n as usize));
        }
    }
    let key = super::descriptors::primitive_key(c, property)?;
    if let Some(length) = length
        && c.layout.name_ref(&c.image, key).as_deref() == Some("length")
    {
        return Ok(Key::Length(length));
    }
    Ok(Key::Named(key))
}

pub(super) fn has(c: &mut Calls<'_>, base: u64, property: u64, own: bool) -> Result<bool, String> {
    if !own && !super::numbers::is_object(c, base) {
        return Err("The right-hand side of in must be an object.".into());
    }
    let base = if own {
        super::boxed::object(c, base)?
    } else {
        base
    };
    let id = match key(c, base, property)? {
        Key::Index(index) => {
            if let Some(NativeCell::Array(a)) = c.vm.native_cell(base)
                && (a.accessor(index).is_some() || a.element(index).is_some_and(|v| v != 0))
            {
                return Ok(true);
            }
            if own {
                return Ok(false);
            }
            c.layout.intern(&c.image, &index.to_string())?
        }
        Key::Length(_) => return Ok(true),
        Key::Named(id) => id,
    };
    if own {
        Ok(super::descriptors::own(c, base, id)?.is_some())
    } else {
        objects::has(c, base, id)
    }
}

pub(super) fn remove(
    c: &mut Calls<'_>,
    base: u64,
    property: u64,
    strict: bool,
) -> Result<bool, String> {
    match key(c, base, property)? {
        Key::Index(index) if matches!(c.vm.native_cell(base), Some(NativeCell::Array(_))) => {
            delete_index(c, base, index, strict)
        }
        Key::Index(index) if matches!(c.vm.native_cell(base), Some(NativeCell::String(s)) if s.unit(index).is_none()) => {
            Ok(true)
        }
        Key::Index(_) | Key::Length(_) if strict => {
            Err("Cannot delete a non-configurable indexed property.".into())
        }
        Key::Index(_) | Key::Length(_) => Ok(false),
        Key::Named(id) => objects::delete(c, base, id, strict),
    }
}

pub(super) fn read(c: &mut Calls<'_>, base: u64, property: u64) -> Result<u64, String> {
    read_with_receiver(c, base, property, base)
}

pub(super) fn write(
    c: &mut Calls<'_>,
    base: u64,
    property: u64,
    value: u64,
    strict: bool,
) -> Result<(), String> {
    if let Some(n) = dec_f64(property)
        && n == n as u32 as f64
        && matches!(c.vm.native_cell(base), Some(NativeCell::Array(_)))
    {
        return arrays::put_index(c, base, value, n as usize, strict).map(|_| ());
    }
    let id = super::descriptors::property_key(c, property)?;
    objects::assign(c, base, id, value, strict)
}

pub(super) fn reflect(c: &mut Calls<'_>, id: u32, args: &[u64]) -> Result<u64, String> {
    let [base, key, ..] = *args else {
        return Err("Expected a Reflect target and property key.".into());
    };
    match id {
        js::REFLECT_DELETE_PROPERTY => remove(c, base, key, false).map(enc_bool),
        js::REFLECT_HAS => has(c, base, key, false).map(enc_bool),
        js::REFLECT_GET => read_with_receiver(c, base, key, args.get(2).copied().unwrap_or(base)),
        js::REFLECT_SET => set_with_receiver(
            c,
            base,
            key,
            args.get(2).copied().unwrap_or(UNDEF),
            args.get(3).copied().unwrap_or(base),
        )
        .map(enc_bool),
        _ => Err("Unknown AOT Reflect operation.".into()),
    }
}

fn read_with_receiver(
    c: &mut Calls<'_>,
    base: u64,
    property: u64,
    receiver: u64,
) -> Result<u64, String> {
    let id = match key(c, base, property)? {
        Key::Index(index) => {
            match c.vm.native_cell(base) {
                Some(NativeCell::Array(a)) => {
                    if let Some(v) = a.element(index).filter(|v| *v != 0) {
                        return Ok(v);
                    }
                }
                Some(NativeCell::String(s)) => {
                    if let Some(unit) = s.unit(index) {
                        let string =
                            FlatString::from_utf16(Header::string(), std::iter::once(unit));
                        return Ok(c.vm.alloc_native(NativeCell::String(string))?.bits);
                    }
                }
                _ => return Err("Invalid indexed AOT receiver.".into()),
            }
            c.layout.intern(&c.image, &index.to_string())?
        }
        Key::Length(length) => return Ok(length),
        Key::Named(id) => id,
    };
    let value = if receiver == base {
        objects::get(c, base, id)?
    } else {
        objects::resolve(c, base, id, true, receiver)?
    };
    Ok(value.unwrap_or(UNDEF))
}

fn set_with_receiver(
    c: &mut Calls<'_>,
    base: u64,
    property: u64,
    value: u64,
    receiver: u64,
) -> Result<bool, String> {
    if !super::numbers::is_object(c, base) {
        return Err("Reflect.set requires an object target.".into());
    }
    let id = super::descriptors::property_key(c, property)?;
    objects::set(c, base, id, value, receiver)
}

#[skathi_macros::aot_fn]
unsafe fn get_with_this(
    instance: InstancePtr,
    base: u64,
    receiver: u64,
    property: u64,
) -> OperationResult {
    // SAFETY: all three operands are live in the active image.
    let c = unsafe { calls(instance) };
    let answer = read_with_receiver(c, base, property, receiver);
    result(c, answer)
}

#[skathi_macros::aot_fn]
unsafe fn reflect_set(
    instance: InstancePtr,
    base: u64,
    property: u64,
    value: u64,
    receiver: u64,
) -> OperationResult {
    // SAFETY: all four operands are live in the active image.
    let c = unsafe { calls(instance) };
    let answer = set_with_receiver(c, base, property, value, receiver).map(u64::from);
    result(c, answer)
}

fn result(c: &mut Calls<'_>, value: Result<u64, String>) -> OperationResult {
    OperationResult {
        value: value.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn get(instance: InstancePtr, base: u64, property: u64) -> OperationResult {
    // SAFETY: this synchronous stub only resolves cells from its active instance.
    let c = unsafe { calls(instance) };
    let value = read(c, base, property);
    result(c, value)
}

#[skathi_macros::aot_fn]
unsafe fn put(instance: InstancePtr, base: u64, property: u64, value: u64, strict: u32) -> u64 {
    // SAFETY: setters run in a nested execution context owned by this VM.
    let c = unsafe { calls(instance) };
    if let Err(e) = write(c, base, property, value, strict != 0) {
        c.fail(e);
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn cached_put<const STRICT: bool>(
    instance: InstancePtr,
    base: u64,
    property: u64,
    value: u64,
) -> u64 {
    // SAFETY: the two cached variants supply strictness through the slot number.
    unsafe { put(instance, base, property, value, u32::from(STRICT)) }
}

#[skathi_macros::aot_fn]
unsafe fn contains<const OWN: bool>(
    instance: InstancePtr,
    base: u64,
    property: u64,
) -> OperationResult {
    // SAFETY: the two operands are scoped to this synchronous property test.
    let c = unsafe { calls(instance) };
    let value = has(c, base, property, OWN).map(u64::from);
    result(c, value)
}

#[skathi_macros::aot_fn]
unsafe fn delete<const STRICT: bool>(
    instance: InstancePtr,
    base: u64,
    property: u64,
) -> OperationResult {
    // SAFETY: the receiver is resolved through the active VM's cell registry.
    let c = unsafe { calls(instance) };
    let value = remove(c, base, property, STRICT).map(u64::from);
    result(c, value)
}

// A zero leaf result transfers to the checked operation, where allocation is permitted.
#[skathi_macros::aot_fn]
unsafe fn leaf_read<const NAMED: bool>(instance: InstancePtr, base: u64, property: u64) -> u64 {
    // SAFETY: own property reads need neither JS allocation nor getters.
    let c = unsafe { calls(instance) };
    let Some(NativeCell::String(s)) = c.vm.native_cell(property) else {
        return 0;
    };
    if let Some(index) = array_index(s) {
        if !NAMED && let Some(NativeCell::Array(a)) = c.vm.native_cell(base) {
            return a.element(index).unwrap_or(0);
        }
        return 0;
    }
    let Some(id) = s
        .try_text()
        .and_then(|name| c.layout.lookup(&c.image, &name))
    else {
        return 0;
    };
    objects::own_data(c, base, id).unwrap_or(0)
}

#[skathi_macros::aot_fn]
unsafe fn leaf_presence(instance: InstancePtr, base: u64, property: u64) -> u64 {
    // SAFETY: only existing own properties yield LeafPresence::Own.
    if unsafe { leaf_read::<false>(instance, base, property) } != 0 {
        3
    } else {
        0
    }
}

#[skathi_macros::aot_fn]
unsafe fn leaf_write(instance: InstancePtr, base: u64, property: u64, value: u64) -> u64 {
    // SAFETY: an existing boxed slot takes a value without widening or moving storage.
    let c = unsafe { calls(instance) };
    if let Some(NativeCell::String(s)) = c.vm.native_cell(property)
        && let Some(index) = array_index(s)
        && let Some(NativeCell::Array(a)) = c.vm.native_cell_mut(base)
        && a.kind() == crate::aot::array::Kind::Boxed
        && a.element(index).is_some_and(|v| v != 0)
        && a.put(index, value).is_ok()
    {
        return 2;
    }
    0
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::GET_BY_VAL] = get as *const ();
    slots[op::GET_BY_VAL_AND_CACHE] = get as *const ();
    slots[op::GET_BY_VAL_OF_PLAIN_LIST] = get as *const ();
    slots[op::PUT_BY_VAL] = put as *const ();
    slots[op::PUT_BY_VAL_AND_CACHE] = cached_put::<true> as *const ();
    slots[op::PUT_BY_VAL_AND_CACHE_SLOPPY] = cached_put::<false> as *const ();
    slots[op::IN_BY_VAL_AND_CACHE] = contains::<false> as *const ();
    slots[op::HAS_OWN_BY_VAL_AND_CACHE] = contains::<true> as *const ();
    slots[op::DELETE_BY_VAL] = delete::<true> as *const ();
    slots[op::DELETE_BY_VAL_SLOPPY] = delete::<false> as *const ();
    slots[op::GET_BY_VAL_WITH_THIS] = get_with_this as *const ();
    slots[op::REFLECT_SET] = reflect_set as *const ();
    slots[op::GET_BY_VAL_GENERIC] = leaf_read::<false> as *const ();
    slots[op::GET_NAMED_BY_VAL_GENERIC] = leaf_read::<true> as *const ();
    slots[op::IN_BY_VAL_GENERIC] = leaf_presence as *const ();
    slots[op::PUT_BY_VAL_GENERIC] = leaf_write as *const ();
}

#[cfg(test)]
mod tests {
    use super::super::{tests::fixture, Value};
    use super::*;

    #[test]
    fn canonical_indices_exclude_the_length_sentinel() {
        for (text, index) in [
            ("0", Some(0)),
            ("42", Some(42)),
            ("4294967294", Some(4294967294)),
            ("-0", None),
            ("00", None),
            ("+1", None),
            ("4294967295", None),
            ("", None),
            ("𝟘", None),
        ] {
            assert_eq!(array_index(&FlatString::new(Header::string(), text)), index);
            assert_eq!(objects::index_name(text), index);
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn leaf_reads_only_return_own_data_and_leave_getters_for_the_checked_path() {
        fixture(
            r#"() {
                const obj = Object.create({ inherited: 8 });
                obj.ascii = 1;
                obj["é"] = 2;
                obj["Ã©"] = 3;
                obj["🦀"] = 4;
                Object.defineProperty(obj, "getter", { get() { this.ascii++; return 5; } });
                return obj;
            }"#,
            |m, f| {
                // SAFETY: the fixture creates an ordinary object owned by the active image.
                let obj = unsafe { m.call(f, &[]) }.unwrap();
                m.collect(true);
                for (key, expected) in [
                    ("inherited", 0),
                    ("getter", 0),
                    ("missing", 0),
                    ("ascii", enc_i32(1)),
                    ("é", enc_i32(2)),
                    ("Ã©", enc_i32(3)),
                    ("🦀", enc_i32(4)),
                ] {
                    let name = m.string(key).unwrap();
                    // SAFETY: the owner, object and key remain live for both synchronous probes.
                    unsafe { m.context() };
                    super::super::callbacks::with_frame(&mut m.vm, |c| {
                        // SAFETY: these leaf operations do not invoke the getter.
                        c.run_native(|p| unsafe {
                            assert_eq!(leaf_read::<false>(p.cast(), obj.bits, name.bits), expected);
                            assert_eq!(leaf_read::<true>(p.cast(), obj.bits, name.bits), expected);
                            0
                        })?;
                        Ok(())
                    })
                    .unwrap();
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn computed_names_survive_collection_on_records_and_the_global() {
        fixture(
            "(o: Record<string,unknown>, key:string, v:unknown) { o[key] = v; return o[key]; }",
            |m, f| {
                let record = m.object(&[]).unwrap();
                let global = m.globals.object.clone();
                for o in [record, global] {
                    let key = m.string("вне образа 🦀").unwrap();
                    let value = m.string("field").unwrap();
                    let ptr = value.bits;
                    // SAFETY: the receiver is an extensible record and the key is a flat string.
                    let read = unsafe { m.call(f, &[o.clone(), key, value]) }.unwrap();
                    assert_eq!(ptr, read.bits);
                    drop(read);
                    m.collect(true);
                    assert!(m.vm.native_cell(o.bits).is_some());
                    assert!(m.vm.native_cell(ptr).is_some());
                    let id = m.layout.key(&m.image, "вне образа 🦀").unwrap();
                    assert_eq!(
                        m.layout.name(&m.image, id).as_deref(),
                        Some("вне образа 🦀")
                    );
                    assert_ne!(id & 0x8000_0000, 0);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn computed_presence_and_delete_distinguish_undefined_from_a_hole() {
        fixture(
            "(o: Record<string,unknown>, key:string, v:unknown) {
            o[key] = v;
            if (!(key in o)) return false;
            delete o[key];
            return !(key in o);
        }",
            |m, f| {
                let a = m.array(&[]).unwrap();
                let o = m.object(&[]).unwrap();
                for (base, name) in [(&o, " динамический "), (&o, "key"), (&a, "01"), (&a, "19")]
                {
                    let key = m.string(name).unwrap();
                    // SAFETY: the receivers have ordinary mutable storage and no accessors.
                    let v = unsafe { m.call(f, &[base.clone(), key, Value::UNDEFINED]) }.unwrap();
                    assert_eq!(v.as_bool(), Some(true), "{name}");
                    m.collect(false);
                }
                let Some(NativeCell::Array(a)) = m.vm.native_cell(a.bits) else {
                    panic!("Expected an array");
                };
                assert_eq!(a.len(), 20);
                assert!(a.elements().all(|v| v == 0));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn strict_primitive_writes_reject_data_but_dispatch_inherited_setters() {
        fixture(
            r#"(s:Record<string,unknown>, key:string) {
                "use strict";
                let hit = false;
                Object.defineProperty(String.prototype, "mark", {
                    configurable: true, set(v) { hit = this === s && v === 4; }
                });
                try { s[key] = 4; }
                catch (e) { return e instanceof TypeError ? "rejected" : "other"; }
                return hit ? "setter" : "stored";
            }"#,
            |m, f| {
                for key in ["length", "0", "extra", "mark"] {
                    let s = m.string("abc").unwrap();
                    let name = m.string(key).unwrap();
                    // SAFETY: the dynamic assignment receives two rooted primitive strings.
                    let result = unsafe { m.call(f, &[s, name]) }.unwrap();
                    let expected = if key == "mark" { "setter" } else { "rejected" };
                    assert_eq!(m.text(&result).unwrap(), expected, "{key}");
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn string_keys_address_individual_utf16_units() {
        fixture("(s:string,key:string) { return s[key]; }", |m, f| {
            let s = m.string("é🦀").unwrap();
            for name in ["length", "0", "1", "2", "3", "01"] {
                let key = m.string(name).unwrap();
                // SAFETY: this reads the length or an index of a flat string with no getter.
                let v = unsafe { m.call(f, &[s.clone(), key]) }.unwrap();
                match name {
                    "length" => assert_eq!(v.as_number(), Some(3.)),
                    "3" | "01" => assert!(v.is_undefined()),
                    _ => {
                        let Some(NativeCell::String(unit)) = m.vm.native_cell(v.bits) else {
                            panic!("Expected a string");
                        };
                        assert_eq!(unit.len(), 1);
                        assert_eq!(
                            unit.unit(0),
                            "é🦀".encode_utf16().nth(name.parse().unwrap())
                        );
                    }
                }
            }
        });
    }
}
