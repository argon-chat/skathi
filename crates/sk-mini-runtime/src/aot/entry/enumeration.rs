use super::{
    descriptors, objects, operations::calls, Array, Calls, Header, NativeCell, OperationResult,
    RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::{op, ty};
use crate::aot::{word, PROGRAM_TABLES};
use redjs::webapi::util::{is_cell, NULL};

const INVALID: &str = "Invalid AOT property order.";

pub(super) fn record_order<'a>(
    c: &Calls<'a>,
    record: &crate::aot::cell::Words,
) -> Result<&'a [[u8; 2]], String> {
    let order = record[1] as usize & 0x7fff;
    let count = (record[1] as usize >> 15) & 0xfff;
    if count == 0 {
        return Ok(&[]);
    }
    let shape = objects::shape(record);
    let layout = objects::layout(&c.image, shape)?;
    if order >= word(layout, 20) as usize {
        return Err("AOT out-of-line property order is unsupported.".into());
    }
    let p = c.image.section(PROGRAM_TABLES).unwrap();
    let at = word(layout, 28) as usize + 4 * order;
    let offset = word(p.get(at..at + 4).ok_or(INVALID)?, 0) as usize;
    let list = p.get(offset..offset + 2 + count * 2).ok_or(INVALID)?;
    if count > u16::from_le_bytes([list[0], list[1]]) as usize {
        return Err(INVALID.into());
    }
    Ok(list[2..].as_chunks::<2>().0)
}

pub(super) fn record_keys(
    c: &Calls<'_>,
    record: &crate::aot::cell::Words,
) -> Result<Vec<u32>, String> {
    let order = record_order(c, record)?;
    if order.is_empty() {
        return Ok(vec![]);
    }
    let fields = objects::fields(&c.image, objects::shape(record))?;
    let mut keys = Vec::with_capacity(order.len());
    for pair in order {
        let index = u16::from_le_bytes(*pair) as usize;
        let f = fields.chunks_exact(12).nth(index).ok_or(INVALID)?;
        if f[4] & 0x40 == 0 {
            keys.push(word(f, 0) & 0xff_ffff);
        }
    }
    Ok(keys)
}

fn index(s: &str) -> u32 {
    if let Ok(i) = s.parse::<u32>()
        && i.to_string() == s
    {
        i
    } else {
        u32::MAX
    }
}

pub(super) struct Property {
    pub(super) name: String,
    pub(super) key: Option<u32>,
    value: u64,
}

impl Property {
    fn id(&self, c: &mut Calls<'_>) -> Result<u32, String> {
        match self.key {
            Some(id) => Ok(id),
            None => c.layout.intern(&c.image, &self.name),
        }
    }

    fn js_name(&self, c: &mut Calls<'_>) -> Result<u64, String> {
        match self.key {
            Some(id) => c.property_name(id),
            None => Ok(c.vm.alloc_native(NativeCell::string(&self.name))?.bits),
        }
    }

    pub(super) fn read(&self, c: &mut Calls<'_>, base: u64) -> Result<Option<u64>, String> {
        let Some(key) = self.key else {
            if let Some(NativeCell::Array(a)) = c.vm.native_cell(base) {
                let Ok(index) = self.name.parse::<usize>() else {
                    return Ok(None);
                };
                return Ok(a
                    .elements()
                    .nth(index)
                    .filter(|&v| v != 0 && a.enumerable(index)));
            }
            if let Some(&NativeCell::Host(_, handle)) = c.vm.native_cell(base) {
                let key = c.layout.intern(&c.image, &self.name)?;
                return c.host_get(handle, key);
            }
            if self.name == "length" {
                return Ok(None);
            }
            return Ok(Some(self.value));
        };
        // A preceding getter may have deleted or redefined this property.
        if !descriptors::property_is_enumerable(c, base, key)? {
            return Ok(None);
        }
        objects::get(c, base, key)
    }
}

pub(super) fn properties(
    c: &mut Calls<'_>,
    base: u64,
    all: bool,
    symbols: bool,
) -> Result<Vec<Property>, String> {
    let mut result = Vec::new();
    if let Some(proxy) = super::proxy::of(c, base) {
        for key in proxy.keys(c)? {
            let symbol = c.image.is_symbol(key);
            if (symbol && !symbols) || (!all && !descriptors::property_is_enumerable(c, base, key)?)
            {
                continue;
            }
            let name = if symbol {
                String::new()
            } else {
                c.layout.name(&c.image, key).ok_or(INVALID)?
            };
            result.push(Property {
                name,
                key: Some(key),
                value: UNDEF,
            });
        }
        return Ok(result);
    }
    let base = if matches!(c.vm.native_cell(base), Some(NativeCell::String(_))) {
        super::boxed::object(c, base)?
    } else {
        base
    };
    let mut keys = match c.vm.native_cell(base) {
        _ if base == c.globals.object.bits => c.globals.keys.clone(),
        Some(NativeCell::Boxed(_)) => {
            if let Some(s) = super::boxed::string(c, base) {
                for i in 0..s.len() as usize {
                    result.push(Property {
                        name: i.to_string(),
                        key: None,
                        value: super::boxed::character(c, s.unit(i).unwrap()),
                    });
                }
                if all {
                    result.push(Property {
                        name: "length".into(),
                        key: None,
                        value: redjs::webapi::util::enc_i32(s.len() as i32),
                    });
                }
            }
            vec![]
        }
        Some(NativeCell::BigInt(_) | NativeCell::Symbol(_)) => vec![],
        Some(NativeCell::Object(o)) => match Header::kind(o[0]) {
            ty::COMPILED_OBJECT => {
                let mut keys = record_keys(c, o)?;
                for f in objects::fields(&c.image, objects::shape(o))?.chunks_exact(12) {
                    let key = word(f, 0) & 0xff_ffff;
                    if f[4] & 0x42 == 0
                        && !keys.contains(&key)
                        && objects::own(c, base, key)?.is_some()
                    {
                        keys.push(key);
                    }
                }
                keys
            }
            ty::ERROR_INSTANCE | ty::FINAL_OBJECT => {
                c.layout.inline_keys(o[0] as u32).ok_or(INVALID)?.to_vec()
            }
            ty::DIRECT_ARGUMENTS => vec![],
            _ => return Err(INVALID.into()),
        },
        Some(NativeCell::Array(a)) => {
            for (i, v) in a.elements().enumerate() {
                if v != 0 && (all || a.enumerable(i)) {
                    result.push(Property {
                        name: i.to_string(),
                        key: None,
                        value: UNDEF,
                    });
                }
            }
            if all {
                result.push(Property {
                    name: "length".into(),
                    key: None,
                    value: redjs::webapi::util::enc_i32(a.len() as i32),
                });
            }
            vec![]
        }
        Some(NativeCell::Host(_, handle)) => {
            for name in c.vm.host_keys(*handle, all) {
                if let Some(key) = c.layout.lookup(&c.image, &name)
                    && objects::own(c, base, key)?.is_some()
                {
                    continue;
                }
                result.push(Property {
                    name,
                    key: None,
                    value: UNDEF,
                });
            }
            vec![]
        }
        Some(
            NativeCell::Closure(_)
            | NativeCell::Bound(_)
            | NativeCell::Method(..)
            | NativeCell::WeakCollection(_)
            | NativeCell::Collection(_),
        ) => vec![],
        None if !is_cell(base) && !matches!(base, NULL | UNDEF) => vec![],
        _ => return Err("Unsupported AOT property enumeration receiver.".into()),
    };
    if let Some(extra) = c.vm.native_cells.added_keys.get(&base) {
        keys.retain(|key| !extra.contains(key));
        keys.extend_from_slice(extra);
    }
    for key in keys {
        if c.image.is_symbol(key) {
            if symbols
                && (all || descriptors::is_enumerable(c, base, key))
                && let Some(value) = objects::own(c, base, key)?
            {
                result.push(Property {
                    name: String::new(),
                    key: Some(key),
                    value,
                });
            }
            continue;
        }
        if !all && !descriptors::is_enumerable(c, base, key) {
            continue;
        }
        let Some(value) = objects::own(c, base, key)? else {
            continue;
        };
        let name = c
            .layout
            .name(&c.image, key)
            .ok_or("Unsupported AOT symbol property.")?;
        result.push(Property {
            name,
            key: Some(key),
            value,
        });
    }
    result.sort_by_cached_key(|p| (p.key.is_some_and(|k| c.image.is_symbol(k)), index(&p.name)));
    Ok(result)
}

fn array(c: &mut Calls<'_>, values: &[u64]) -> Result<u64, String> {
    Ok(c.vm
        .alloc_native(NativeCell::Array(Array::new(values)?))?
        .bits)
}

pub(super) enum Form {
    Keys,
    Names,
    Symbols,
    All,
    Values,
    Entries,
}

pub(super) fn list(c: &mut Calls<'_>, base: u64, form: Form) -> Result<u64, String> {
    let symbols = matches!(form, Form::Symbols | Form::All);
    let entries = match form {
        Form::Entries | Form::Values => copy_keys(c, base, false)?,
        _ => properties(c, base, symbols || matches!(form, Form::Names), symbols)?,
    };
    let mut values = Vec::with_capacity(entries.len());
    for property in entries {
        if let Some(key) = property.key
            && c.image.is_symbol(key)
        {
            let symbol = match c.vm.native_cells.symbols.get(&key) {
                Some(&value) => value,
                None => c.property_name(key)?,
            };
            values.push(symbol);
        } else if matches!(form, Form::Symbols) {
            continue;
        } else if matches!(form, Form::Keys | Form::Names | Form::All) {
            values.push(property.js_name(c)?);
        } else if let Some(value) = property.read(c, base)? {
            if matches!(form, Form::Entries) {
                let key = property.js_name(c)?;
                values.push(array(c, &[key, value])?);
            } else {
                values.push(value);
            }
        }
    }
    array(c, &values)
}

pub(super) fn descriptors(c: &mut Calls<'_>, base: u64) -> Result<u64, String> {
    let base = super::boxed::object(c, base)?;
    let target = c.new_object(c.bindings.intrinsics[&super::intrinsics::OBJECT_PROTOTYPE].bits)?;
    for prop in properties(c, base, true, true)? {
        let key = prop.id(c)?;
        if let Some(desc) = descriptors::own(c, base, key)? {
            let value = descriptors::descriptor(c, desc.value, desc.attrs, desc.pair)?;
            descriptors::define_field(c, target, key, value)?;
        }
    }
    Ok(target)
}

fn copy_keys(c: &mut Calls<'_>, base: u64, symbols: bool) -> Result<Vec<Property>, String> {
    let all = !matches!(c.vm.native_cell(base), Some(NativeCell::Host(..)));
    properties(c, base, all, symbols)
}

pub(super) fn define_properties(
    c: &mut Calls<'_>,
    target: u64,
    source: u64,
) -> Result<u64, String> {
    if !super::numbers::is_object(c, target) {
        return Err("Object.defineProperties requires an object target.".into());
    }
    let mut pending = vec![];
    for prop in copy_keys(c, source, true)? {
        if let Some(value) = prop.read(c, source)? {
            pending.push((prop.id(c)?, descriptors::read_descriptor(c, value)?));
        }
    }
    for (key, desc) in pending {
        desc.define(c, target, key)?;
    }
    Ok(target)
}

pub(super) fn assign(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let Some((&target, sources)) = args.split_first() else {
        return Err("Object.assign requires a target.".into());
    };
    if !matches!(
        c.vm.native_cell(target),
        Some(NativeCell::Object(_) | NativeCell::Closure(_) | NativeCell::Array(_))
    ) {
        return Err("Object.assign requires an ordinary AOT target.".into());
    }
    for &source in sources {
        if matches!(source, NULL | UNDEF) {
            continue;
        }
        for property in copy_keys(c, source, true)? {
            let Some(value) = property.read(c, source)? else {
                continue;
            };
            if property.name == "__proto__" {
                return Err("Object.assign requires the prototype accessor for __proto__.".into());
            }
            let id = property.id(c)?;
            objects::put(c, target, id, value)?;
        }
    }
    Ok(target)
}

type InstancePtr = *const *const RuntimeTable;

unsafe extern "sysv64" fn keys(instance: InstancePtr, base: u64, kind: u32) -> OperationResult {
    // SAFETY: the active image holds the receiver during this synchronous call.
    let c = unsafe { calls(instance) };
    let value = match kind {
        0 => list(c, base, Form::Keys),
        1 => list(c, base, Form::Names),
        2 => list(c, base, Form::Symbols),
        3 => list(c, base, Form::All),
        _ => Err("Unknown AOT key enumeration mode.".into()),
    }
    .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn values<const PAIRS: bool>(
    instance: InstancePtr,
    base: u64,
) -> OperationResult {
    // SAFETY: all returned cells are allocated by the executing instance.
    let c = unsafe { calls(instance) };
    let value = list(c, base, if PAIRS { Form::Entries } else { Form::Values })
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn copy(instance: InstancePtr, target: u64, source: u64) -> OperationResult {
    // SAFETY: both ordinary objects belong to the executing image.
    let c = unsafe { calls(instance) };
    if [target, source].iter().any(|key| {
        c.vm.native_cells
            .accessors
            .get(key)
            .is_some_and(|map| !map.is_empty())
    }) {
        return OperationResult {
            value: 0,
            exception: 0,
        };
    }
    let value = assign(c, &[target, source])
        .map(|_| 1)
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

fn copy_fields(
    c: &mut Calls<'_>,
    target: u64,
    source: u64,
    run: u32,
    keys: &[u64],
    assign: bool,
) -> Result<u64, String> {
    if matches!(source, NULL | UNDEF) {
        return Ok(target);
    }
    let mut excluded = Vec::new();
    if run != 0 {
        let runs = c.image.records(9, 4)?;
        let at = (run as usize - 1) * 4;
        let row = runs
            .get(at..at + 8)
            .ok_or("Invalid AOT property exclusion index.")?;
        let start = word(row, 0) as usize + 1;
        let end = word(row, 4) as usize;
        let values = runs
            .get(start * 4..end * 4)
            .ok_or("Invalid AOT property exclusion list.")?;
        excluded.extend(values.chunks_exact(4).map(|p| word(p, 0)));
    }
    for &value in keys {
        excluded.push(descriptors::property_key(c, value)?);
    }
    for property in copy_keys(c, source, true)? {
        let key = property.id(c)?;
        if excluded.contains(&key) {
            continue;
        }
        if let Some(value) = property.read(c, source)? {
            if assign {
                objects::put(c, target, key, value)?;
            } else {
                descriptors::define_field(c, target, key, value)?;
            }
        }
    }
    Ok(target)
}

unsafe extern "sysv64" fn spread(
    instance: InstancePtr,
    target: u64,
    source: u64,
    run: u32,
    count: u32,
    keys: *const u64,
) -> u64 {
    // SAFETY: the stub spills count dynamic exclusions on its calling frame.
    let (c, args) = unsafe { (calls(instance), super::arrays::arguments(count, keys)) };
    if let Err(e) = args.and_then(|keys| copy_fields(c, target, source, run, keys, false)) {
        c.fail(e);
    }
    0
}

unsafe extern "sysv64" fn copy_two(p: InstancePtr, first: u64, second: u64) -> u64 {
    // SAFETY: both sources stay live for the duration of this speculative copy.
    let c = unsafe { calls(p) };
    if [first, second].iter().any(|&v| {
        !matches!(c.vm.native_cell(v), Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::FINAL_OBJECT)
            || c.vm.native_cells.accessors.contains_key(&v)
    }) {
        return 0;
    }
    let result = (|| {
        let words = c.layout.object(None, vec![], &[])?;
        let target = c.vm.alloc_native(NativeCell::Object(words))?.bits;
        copy_fields(c, target, first, 0, &[], false)?;
        copy_fields(c, target, second, 0, &[], false)
    })();
    result.unwrap_or(0)
}

unsafe extern "sysv64" fn clone_object<const ASSIGN: bool>(
    instance: InstancePtr,
    source: u64,
    run: u32,
    count: u32,
    keys: *const u64,
) -> OperationResult {
    // SAFETY: the source and exclusions are rooted by the suspended stub.
    let (c, args) = unsafe { (calls(instance), super::arrays::arguments(count, keys)) };
    let value = args
        .and_then(|keys| {
            let words = c.layout.object(None, vec![], &[])?;
            let target = c.vm.alloc_native(NativeCell::Object(words))?.bits;
            copy_fields(c, target, source, run, keys, ASSIGN)
        })
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn copy_and_define(
    instance: InstancePtr,
    source: u64,
    _first: u32,
    count: u32,
    list: *const u64,
) -> OperationResult {
    // SAFETY: the header word is followed by count names and count boxed values.
    let (c, args) = unsafe {
        (
            calls(instance),
            super::arrays::arguments(count.saturating_mul(2).saturating_add(1), list),
        )
    };
    let value = args
        .and_then(|args| {
            let words = c.layout.object(None, vec![], &[])?;
            let target = c.vm.alloc_native(NativeCell::Object(words))?.bits;
            copy_fields(c, target, source, 0, &[], false)?;
            let (names, values) = args[1..].split_at(count as usize);
            for (&key, &value) in names.iter().zip(values) {
                descriptors::define_field(c, target, key as u32, value)?;
            }
            Ok(target)
        })
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

mod for_in {
    use super::{
        calls, descriptors, objects, properties, Calls, InstancePtr, NativeCell, OperationResult,
        ENTRY_COUNT, NULL, UNDEF,
    };
    use crate::aot::abi::op;
    use crate::aot::cell::{Header, Words};
    use std::collections::HashSet;

    const PREFIX: usize = 8;

    pub(in crate::aot::entry) fn create(c: &mut Calls<'_>, mut base: u64) -> Result<u64, String> {
        let mut names = vec![];
        let mut seen = HashSet::new();
        for _ in 0..256 {
            if matches!(base, NULL | UNDEF) {
                break;
            }
            for prop in properties(c, base, true, false)? {
                let key = prop.id(c)?;
                if !seen.insert(key) || !descriptors::property_is_enumerable(c, base, key)? {
                    continue;
                }
                names.push(prop.js_name(c)?);
            }
            base = objects::parent(c, base);
        }
        // Leave endOwnPropertyIndex and the structure cache zero. Recheck each name on advance.
        let mut words = Words::new(PREFIX + names.len());
        words[0] = Header::enumerator().bits();
        words[1] = words.address() + PREFIX as u64 * 8;
        words[4] = names.len() as u64;
        words[PREFIX..].copy_from_slice(&names);
        Ok(c.vm.alloc_native(NativeCell::Object(words))?.bits)
    }

    pub(in crate::aot::entry) fn advance(
        c: &mut Calls<'_>,
        enumerator: u64,
        base: u64,
        mut position: u64,
    ) -> Result<(u64, u64), String> {
        loop {
            let Some(NativeCell::Object(o)) = c.vm.native_cell(enumerator) else {
                return Err("Expected an AOT property enumerator.".into());
            };
            let names = o.get(PREFIX..).ok_or("Invalid AOT property enumerator.")?;
            let Some(&name) = names.get(position as usize) else {
                return Ok((0, names.len() as u64));
            };
            let key = descriptors::property_key(c, name)?;
            let mut current = super::super::boxed::object(c, base)?;
            for _ in 0..256 {
                if current == NULL {
                    break;
                }
                if let Some(desc) = descriptors::own(c, current, key)? {
                    if desc.attrs & descriptors::ENUMERABLE != 0 {
                        return Ok((name, position));
                    }
                    break;
                }
                current = objects::parent(c, current);
            }
            position += 1;
        }
    }

    unsafe extern "sysv64" fn enumerate(instance: InstancePtr, base: u64) -> OperationResult {
        // SAFETY: the stub keeps the source object live during enumeration.
        let c = unsafe { calls(instance) };
        let value = create(c, base).unwrap_or_else(|e| c.fail(e));
        OperationResult {
            value,
            exception: 0,
        }
    }

    #[repr(C)]
    struct Step {
        name: u64,
        position: u64,
    }

    unsafe extern "sysv64" fn next(
        instance: InstancePtr,
        enumerator: u64,
        base: u64,
        position: u64,
    ) -> Step {
        // SAFETY: the name and the current position are returned in the two result registers.
        let c = unsafe { calls(instance) };
        let (name, position) = advance(c, enumerator, base, position).unwrap_or_else(|e| {
            c.fail(e);
            (0, 0)
        });
        Step { name, position }
    }

    unsafe extern "sysv64" fn get(
        instance: InstancePtr,
        base: u64,
        key: u64,
        _enumerator: u64,
    ) -> OperationResult {
        // SAFETY: the name is held by the current enumerator.
        let c = unsafe { calls(instance) };
        let value = super::super::keyed::read(c, base, key).unwrap_or_else(|e| c.fail(e));
        OperationResult {
            value,
            exception: 0,
        }
    }

    pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
        slots[op::GET_PROPERTY_ENUMERATOR] = enumerate as *const ();
        slots[op::ENUMERATOR_NEXT] = next as *const ();
        slots[op::ENUMERATOR_GET_BY_VAL] = get as *const ();
    }

    #[cfg(test)]
    mod tests {
        use crate::aot::entry::tests::fixture;
        use crate::aot::Value;

        #[test]
        #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
        fn enumerable_keys_include_inherited_names_once() {
            fixture(
                "(o: Record<string,number>) { if(o.b<0)return 0;const x=Object.create(o); x.a=5; x.c=7; let n=0; for(const key in x) n+=x[key]; return n; }",
                |m, f| {
                    let item = m
                        .object(&[("a", Value::number(1.)), ("b", Value::number(3.))])
                        .unwrap();
                    // SAFETY: the loop visits a finite chain of ordinary objects.
                    let got = unsafe { m.call(f, &[item]) }.unwrap();
                    assert_eq!(got.as_number(), Some(15.));
                },
            );
        }
    }
}
pub(super) use for_in::{advance, create};

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    for_in::install(slots);
    slots[op::COPY_DATA_PROPERTIES] = spread as *const ();
    slots[op::COPY_OBJECT] = clone_object::<false> as *const ();
    slots[op::ASSIGN_TO_NEW_OBJECT] = clone_object::<true> as *const ();
    slots[op::COPY_OBJECT_AND_DEFINE] = copy_and_define as *const ();
    slots[op::TRY_COPY_TWO_OBJECTS] = copy_two as *const ();
    slots[op::COPY_DATA_PROPERTIES_BY_FIELD_MAP] = spread as *const ();
    slots[op::OWN_PROPERTY_KEYS] = keys as *const ();
    slots[op::OBJECT_VALUES] = values::<false> as *const ();
    slots[op::OBJECT_ENTRIES] = values::<true> as *const ();
    slots[op::OBJECT_ASSIGN_WITHOUT_CODE] = copy as *const ();
    slots[op::OBJECT_ASSIGN_WITHOUT_GETTERS] = copy as *const ();
}

#[cfg(test)]
mod tests {
    use super::super::{tests::fixture, Value};
    use super::*;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn descriptors_keep_non_enumerable_symbols_without_running_getters() {
        let bytes = super::super::tests::compile(
            r#"
            let runs = 0;
            const token = Symbol("id");
            const obj = { get count(){return ++runs;}, [token]: 42 };
            Object.defineProperty(obj, "hidden", {value:"secret"});
            const descriptors = Object.getOwnPropertyDescriptors(obj);
            globalThis.result = descriptors[token].value;
            globalThis.hidden = descriptors["hidden"].enumerable;
            globalThis.runs = runs;
            globalThis.getter = typeof descriptors.count.get;
        "#,
        );
        let image = crate::aot::Image::parse(&bytes).unwrap();
        let mut m = super::super::Instance::new(&image).unwrap();
        // SAFETY: this synchronous module inspects its own properties.
        unsafe { m.evaluate(1) }.unwrap();
        m.collect(true);
        assert_eq!(m.global("result").unwrap().as_number(), Some(42.));
        assert_eq!(m.global("hidden").unwrap().as_bool(), Some(false));
        assert_eq!(m.global("runs").unwrap().as_number(), Some(0.));
        let result = m.global("getter").unwrap();
        assert_eq!(m.text(&result).unwrap(), "function");
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn reflection_retains_symbols_and_reads_inherited_accessors() {
        let bytes = super::super::tests::compile(
            r#"
            const token = Symbol("id");
            const obj = Object.create(null);
            Object.defineProperties(obj, {
                title: {value:" abc ", enumerable: true},
                [token]: {value: 1}
            });
            const parent = {title:"fallback",get upper(){return this.title.trim().toUpperCase()}};
            Object.setPrototypeOf(obj,parent);
            globalThis.result = obj.upper;
            globalThis.same = Reflect.ownKeys(obj)[1] === token;
            globalThis.hasResult = Reflect.ownKeys(globalThis).includes("result");
        "#,
        );
        let image = crate::aot::Image::parse(&bytes).unwrap();
        let mut m = super::super::Instance::new(&image).unwrap();
        // SAFETY: this synchronous module only reads and defines ordinary properties.
        unsafe { m.evaluate(1) }.unwrap();
        m.collect(true);
        assert_eq!(m.global("same").unwrap().as_bool(), Some(true));
        assert_eq!(m.global("hasResult").unwrap().as_bool(), Some(true));
        let result = m.global("result").unwrap();
        assert_eq!(m.text(&result).unwrap(), "ABC");
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn object_spread_keeps_symbols_and_excludes_rest_keys() {
        let bytes = super::super::tests::compile(
            r#"
            const symbol = Symbol("retained");
            function copy(input: {ignored: number; value: number; [symbol]: string}) {
                const { ignored, ...rest } = input;
                return { ...rest, value: 42 };
            }
            const result = copy({ ignored: 1, value: 0, [symbol]: "ok" });
            globalThis.answer = result.value;
            globalThis.retained = result[symbol];
            globalThis.excluded = (result as {ignored?:number}).ignored;
        "#,
        );
        let image = crate::aot::Image::parse(&bytes).unwrap();
        let mut m = super::super::Instance::new(&image).unwrap();
        // SAFETY: this synchronous module copies data properties of ordinary objects.
        unsafe { m.evaluate(1) }.unwrap();
        m.collect(true);
        assert_eq!(m.global("answer").unwrap().as_number(), Some(42.));
        let retained = m.global("retained").unwrap();
        assert_eq!(m.text(&retained).unwrap(), "ok");
        assert!(m.global("excluded").unwrap().is_undefined());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn record_key_order_comes_from_the_literal_not_slot_offsets() {
        let source =
            "(x:unknown,y:unknown,o:object|null){if(o===null)return {y,x};return Object.keys(o);}";
        fixture(source, |m, f| {
            // SAFETY: the first call creates the record, the second lists its named fields.
            let record =
                unsafe { m.call(f, &[Value::NULL, Value::UNDEFINED, Value::NULL]) }.unwrap();
            m.collect(true);
            // SAFETY: the image only receives its own record.
            let result = unsafe { m.call(f, &[Value::NULL, Value::NULL, record]) }.unwrap();
            let Some(NativeCell::Array(a)) = m.vm.native_cell(result.bits) else {
                panic!()
            };
            let keys = a
                .elements()
                .map(|k| match m.vm.native_cell(k) {
                    Some(NativeCell::String(s)) => s.to_string_lossy(),
                    _ => panic!(),
                })
                .collect::<Vec<_>>();
            assert_eq!(keys, ["y", "x"]);
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn assign_and_values_preserve_order_and_skip_non_enumerable_data() {
        let source = "(target:object,source:object,name:string){
            Object.defineProperty(source,name,{value:13,enumerable:false});
            return Object.values(Object.assign(target,source));
        }";
        fixture(source, |m, f| {
            let target = m.object(&[("name", Value::number(1.))]).unwrap();
            let source = m
                .object(&[("value", Value::number(2.)), ("name", Value::number(3.))])
                .unwrap();
            let name = m.string("invisible").unwrap();
            // SAFETY: both operands have plain boxed data fields and no getters.
            let result = unsafe { m.call(f, &[target, source, name]) }.unwrap();
            let Some(NativeCell::Array(a)) = m.vm.native_cell(result.bits) else {
                panic!()
            };
            assert_eq!(
                a.elements().collect::<Vec<_>>(),
                [Value::number(3.).bits, Value::number(2.).bits]
            );
        });
    }
}
