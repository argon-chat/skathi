use super::{
    operations::calls, Calls, Header, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::{js, op, ty};
use crate::aot::cell::Words;
use redjs::webapi::util::{dec_f64, enc_bool, enc_i32};

mod iterator;
mod methods;
pub(super) use iterator::{for_each, is_iterator, iterator_call, step};
pub(super) use methods::{group_by, set_operation};

struct Map;
#[skathi_macros::aot_class(Map)]
impl Map {
    #[getter(size)]
    fn length(c: &mut Calls<'_>, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        if !storage(c, receiver)?.0 {
            return Err("Map.size requires a Map receiver.".into());
        }
        size(c, receiver)
    }
    #[constructor]
    fn new_map(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        constructor(c, true, args.first().copied().unwrap_or(UNDEF))
    }
    #[static_method(groupBy)]
    fn group(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        group_by(c, js::MAP_GROUP_BY, args)
    }
    #[method(getOrInsert, getOrInsertComputed)]
    fn insert(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        if !storage(c, receiver)?.0 {
            return Err("Map insertion requires a Map.".into());
        }
        let key = normalize(args.first().copied().unwrap_or(UNDEF));
        let arg = args.get(1).copied().unwrap_or(UNDEF);
        let compute = id == js::MAP_PROTO_GET_OR_INSERT_COMPUTED;
        if compute && !c.callable(arg) {
            return Err("Map.getOrInsertComputed requires a callback.".into());
        }
        if let Some((_, value)) = entries(c, receiver)?.1.find(|&(k, _)| same(c, k, key)) {
            return Ok(value);
        }
        let value = if compute {
            c.host_call(arg, UNDEF, &[key])?
        } else {
            arg
        };
        method(c, receiver, "set", &[key, value])?;
        Ok(value)
    }
    #[dispatch]
    fn dispatch(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        collection_method(c, true, id, receiver, args)
    }
}

struct Set;
#[skathi_macros::aot_class(Set)]
impl Set {
    #[getter(size)]
    fn length(c: &mut Calls<'_>, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        if storage(c, receiver)?.0 {
            return Err("Set.size requires a Set receiver.".into());
        }
        size(c, receiver)
    }
    #[constructor]
    fn new_set(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        constructor(c, false, args.first().copied().unwrap_or(UNDEF))
    }
    #[method(
        difference,
        union,
        symmetricDifference,
        intersection,
        isSubsetOf,
        isSupersetOf,
        isDisjointFrom
    )]
    fn operation(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        set_operation(c, id, receiver, args.first().copied().unwrap_or(UNDEF))
    }
    #[dispatch]
    fn dispatch(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        collection_method(c, false, id, receiver, args)
    }
}

fn collection_method(
    c: &mut Calls<'_>,
    map: bool,
    id: u32,
    receiver: u64,
    args: &[u64],
) -> Result<u64, String> {
    if storage(c, receiver)?.0 != map {
        return Err("Incompatible collection receiver.".into());
    }
    let spec = if map {
        &crate::aot::abi::builtin::Map
    } else {
        &crate::aot::abi::builtin::Set
    };
    match spec.method_name(id)? {
        "forEach" => for_each(c, receiver, map, args),
        "keys" | "values" | "entries" => iterator_call(c, id, receiver),
        name => method(c, receiver, name, args),
    }
}

const KEY_MULTIPLIER: u64 = 0x9e3779b97f4a7c15;
const WIDE_KEYS: u64 = 0x80 << 40;
const WIDE_VALUES: u64 = 8 << 48;
const INVALID: &str = "Invalid AOT collection storage.";
const MAX_CAPACITY: usize = 1 << 22;

pub(super) fn create(c: &mut Calls<'_>, map: bool) -> Result<u64, String> {
    c.layout.words[c.layout.base + 0x2328 / 8] = KEY_MULTIPLIER;
    let mut words = Words::new(4);
    words[0] = Header::collection(map).bits();
    let owner = c.vm.alloc_native(NativeCell::Collection(words))?.bits;
    let proto = if map {
        js::MAP_PROTOTYPE
    } else {
        js::SET_PROTOTYPE
    };
    if let Some(proto) = c.bindings.intrinsics.get(&proto) {
        c.vm.native_cells.prototypes.insert(owner, proto.bits);
    }
    Ok(owner)
}

pub(super) fn constructor(c: &mut Calls<'_>, map: bool, input: u64) -> Result<u64, String> {
    let owner = create(c, map)?;
    if matches!(input, UNDEF | redjs::webapi::util::NULL) {
        return Ok(owner);
    }
    let entries = super::arrays::iterable(c, input)?;
    for v in entries {
        if map {
            let Some(NativeCell::Array(pair)) = c.vm.native_cell(v) else {
                return Err("Each AOT Map entry must be a key-value pair.".into());
            };
            let args = {
                let mut values = pair.elements().map(|x| if x == 0 { UNDEF } else { x });
                [
                    values.next().unwrap_or(UNDEF),
                    values.next().unwrap_or(UNDEF),
                ]
            };
            method(c, owner, "set", &args)?;
        } else {
            method(c, owner, "add", &[if v == 0 { UNDEF } else { v }])?;
        }
    }
    Ok(owner)
}

fn text_hash(units: impl Iterator<Item = u16>) -> u32 {
    let h = units.fold(2166136261u32, |h, u| {
        (h ^ u32::from(u)).wrapping_mul(16777619)
    });
    (h & 0xff_ffff).max(1)
}

unsafe extern "sysv64" fn hash_impl(ptr: *const u8) -> u64 {
    // SAFETY: the stub supplies a resolved StringImpl with readable characters.
    unsafe {
        let len = ptr.add(4).cast::<u32>().read() as usize;
        let data = ptr.add(8).cast::<*const u8>().read();
        let flags = ptr.add(16).cast::<u32>().read();
        if flags >> 8 != 0 {
            return (flags >> 8).into();
        }
        if flags & 4 != 0 {
            text_hash(
                std::slice::from_raw_parts(data, len)
                    .iter()
                    .copied()
                    .map(u16::from),
            )
            .into()
        } else {
            text_hash(
                std::slice::from_raw_parts(data.cast::<u16>(), len)
                    .iter()
                    .copied(),
            )
            .into()
        }
    }
}

fn hash(c: &Calls<'_>, key: u64) -> u32 {
    if let Some(NativeCell::BigInt(words)) = c.vm.native_cell(key) {
        return text_hash(words[2..].iter().flat_map(|&word| {
            [
                word as u16,
                (word >> 16) as u16,
                (word >> 32) as u16,
                (word >> 48) as u16,
            ]
        }));
    }
    if let Some(NativeCell::String(s)) = c.vm.native_cell(key) {
        return text_hash((0..s.len() as usize).filter_map(|i| s.unit(i)));
    }
    let product = u128::from(key) * u128::from(KEY_MULTIPLIER);
    ((product ^ (product >> 64)) as u32) & 0xff_ffff
}

fn normalize(key: u64) -> u64 {
    if let Some(n) = dec_f64(key)
        && n == n as i32 as f64
    {
        return enc_i32(n as i32);
    }
    key
}

fn same(c: &Calls<'_>, a: u64, b: u64) -> bool {
    c.equal(a, b, false)
        || dec_f64(a).is_some_and(f64::is_nan) && dec_f64(b).is_some_and(f64::is_nan)
}

fn storage(c: &Calls<'_>, owner: u64) -> Result<(bool, u64), String> {
    let Some(NativeCell::Collection(cell)) = c.vm.native_cell(owner) else {
        return Err("Expected an AOT Map or Set.".into());
    };
    Ok((Header::kind(cell[0]) == ty::JS_MAP, cell[2]))
}

pub(super) fn size(c: &Calls<'_>, owner: u64) -> Result<u64, String> {
    let (_, ptr) = storage(c, owner)?;
    if ptr == 0 {
        return Ok(enc_i32(0));
    }
    let Some(NativeCell::CompactTable(t, _)) = c.vm.native_cell(ptr) else {
        return Err(INVALID.into());
    };
    Ok(enc_i32((t[1] >> 32) as i32))
}

fn byte_index(words: &mut [u64]) -> &mut [u8] {
    // SAFETY: the complete byte range is initialized and exclusively borrowed.
    unsafe {
        std::slice::from_raw_parts_mut(words.as_mut_ptr().cast(), std::mem::size_of_val(words))
    }
}

pub(super) fn from_data(
    c: &mut Calls<'_>,
    map: bool,
    mut pairs: Vec<(u64, u64)>,
) -> Result<u64, String> {
    let owner = create(c, map)?;
    // Data literals intern strings and create distinct object literals. Normalize
    // numeric keys before collapsing duplicate entries in insertion order.
    let mut positions = std::collections::HashMap::<u64, usize>::with_capacity(pairs.len());
    let mut len = 0;
    for i in 0..pairs.len() {
        let (key, value) = pairs[i];
        let key = normalize(key);
        let position = *positions.entry(key).or_insert(len);
        pairs[position] = (key, value);
        len += usize::from(position == len);
    }
    build(c, owner, map, &pairs[..len])?;
    Ok(owner)
}

fn build(c: &mut Calls<'_>, owner: u64, map: bool, entries: &[(u64, u64)]) -> Result<(), String> {
    build_with_capacity(c, owner, map, entries, entries.len())
}

unsafe extern "sysv64" fn reserve(p: InstancePtr, owner: u64, source: u64) {
    // SAFETY: the calling stub holds the table and source array live.
    let c = unsafe { calls(p) };
    let Some(NativeCell::Array(a)) = c.vm.native_cell(source) else {
        return;
    };
    let extra = a.len();
    if extra <= 8 {
        return;
    }
    let Ok((map, items)) = entries(c, owner) else {
        return;
    };
    let items = items.collect::<Vec<_>>();
    let capacity = items.len() + extra;
    if capacity <= MAX_CAPACITY {
        if let Err(e) = build_with_capacity(c, owner, map, &items, capacity) {
            c.fail(e);
        }
        c.vm.native_store(owner);
    }
}

fn build_with_capacity(
    c: &mut Calls<'_>,
    owner: u64,
    map: bool,
    entries: &[(u64, u64)],
    capacity: usize,
) -> Result<(), String> {
    let mut ptr = 0;
    if capacity > 0 {
        let cap = capacity.max(8).next_power_of_two();
        if cap > MAX_CAPACITY {
            return Err("AOT collection capacity exceeded.".into());
        }
        let count = entries.len() as u64;
        let slots = if cap == 8 { 0 } else { 2 * cap };
        let width = if cap <= 254 { 1 } else { 3 };
        let index_len = (slots * (width + 1)).max(8);
        let start = 3 + index_len / 8;
        let mut table = Words::new(start + cap * (1 + usize::from(map)));
        table[0] = Header::compact_table().bits();
        table[1] = count | count << 32;
        let kinds = WIDE_KEYS | if map { WIDE_VALUES } else { 0 };
        table[2] = cap as u64
            | kinds
            | (u64::from((index_len / 2).ilog2()) << 40)
            | (u64::from(slots.max(1).ilog2()) << 32);
        for (i, &(key, value)) in entries.iter().enumerate() {
            let h = hash(c, key);
            let index = byte_index(&mut table[3..start]);
            if slots == 0 {
                index[i] = (h >> 16) as u8;
            } else {
                let mut at = (h as usize) & (slots - 1);
                if index[at] != 0 {
                    index[at] |= 1;
                    at &= !7;
                    while index[at] != 0 {
                        at = (at + 1) & (slots - 1);
                    }
                }
                index[at] = 0x80 | ((h >> 18) as u8) << 1;
                let entry = slots + at * width;
                index[entry..entry + width].copy_from_slice(&i.to_le_bytes()[..width]);
            }
            table[start + i] = key;
            if map {
                table[start + cap + i] = value;
            }
        }
        ptr =
            c.vm.alloc_native(NativeCell::CompactTable(table, start))?
                .bits;
    }
    let Some(NativeCell::Collection(cell)) = c.vm.native_cell_mut(owner) else {
        return Err(INVALID.into());
    };
    let old = std::mem::replace(&mut cell[2], ptr);
    cell[3] = 0;
    if old != 0 {
        iterator::replace_table(c, old, ptr, entries)?;
    }
    Ok(())
}

pub(super) fn columns<'a>(
    c: &'a Calls<'_>,
    owner: u64,
) -> Result<(bool, &'a [u64], &'a [u64]), String> {
    let (map, ptr) = storage(c, owner)?;
    let (keys, values): (&[u64], &[u64]) = if ptr == 0 {
        (&[], &[])
    } else {
        let Some(NativeCell::CompactTable(t, start)) = c.vm.native_cell(ptr) else {
            return Err(INVALID.into());
        };
        let cap = t[2] as u32 as usize;
        let used = t[1] as u32 as usize;
        if used > cap || t[2] & WIDE_KEYS == 0 || (map && t[2] & WIDE_VALUES == 0) {
            return Err(INVALID.into());
        }
        let keys = t.get(*start..*start + used).ok_or(INVALID)?;
        let values = if map {
            t.get(*start + cap..*start + cap + used).ok_or(INVALID)?
        } else {
            keys
        };
        (keys, values)
    };
    Ok((map, keys, values))
}

pub(super) fn entries<'a>(
    c: &'a Calls<'_>,
    owner: u64,
) -> Result<(bool, impl Iterator<Item = (u64, u64)> + 'a), String> {
    let (map, keys, values) = columns(c, owner)?;
    Ok((
        map,
        keys.iter()
            .copied()
            .zip(values.iter().copied())
            .filter(|&(key, _)| key != 0),
    ))
}

pub(super) fn method(
    c: &mut Calls<'_>,
    owner: u64,
    name: &str,
    args: &[u64],
) -> Result<u64, String> {
    if name == "clear" {
        let (map, _) = storage(c, owner)?;
        build(c, owner, map, &[])?;
        return Ok(UNDEF);
    }
    let key = normalize(args.first().copied().unwrap_or(UNDEF));
    let value = args.get(1).copied().unwrap_or(UNDEF);
    let (map, members) = entries(c, owner)?;
    let mut entries = Vec::new();
    let mut found = false;
    for (k, v) in members {
        if same(c, k, key) {
            found = true;
            match name {
                "get" if map => return Ok(v),
                "has" => return Ok(enc_bool(true)),
                "delete" => continue,
                "set" if map => {
                    entries.push((k, value));
                    continue;
                }
                "add" if !map => return Ok(owner),
                _ => return Err(INVALID.into()),
            }
        }
        if !matches!(name, "get" | "has") {
            entries.push((k, v));
        }
    }
    match name {
        "get" if map => return Ok(UNDEF),
        "has" => return Ok(enc_bool(false)),
        "delete" if !found => return Ok(enc_bool(false)),
        "delete" => {}
        "set" if map => {
            if !found {
                entries.push((key, value));
            }
        }
        "add" if !map => entries.push((key, key)),
        _ => return Err("Invalid Map or Set operation.".into()),
    }
    build(c, owner, map, &entries)?;
    Ok(if name == "delete" {
        enc_bool(true)
    } else {
        owner
    })
}

type InstancePtr = *const *const RuntimeTable;

unsafe extern "sysv64" fn new<const MAP: bool>(instance: InstancePtr) -> u64 {
    // SAFETY: the allocation belongs to the active image.
    let c = unsafe { calls(instance) };
    create(c, MAP).unwrap_or_else(|e| c.fail(e))
}

unsafe extern "sysv64" fn from_iterable<const MAP: bool, const TRY: bool>(
    instance: InstancePtr,
    input: u64,
) -> OperationResult {
    // SAFETY: the stub keeps its iterable and the active instance live.
    let c = unsafe { calls(instance) };
    let value = if TRY && !matches!(c.vm.native_cell(input), Some(NativeCell::Array(_))) {
        0
    } else {
        constructor(c, MAP, input).unwrap_or_else(|e| c.fail(e))
    };
    OperationResult {
        value,
        exception: 0,
    }
}

macro_rules! op {
    ($name:ident,$method:literal $(,$arg:ident)*)=>{
        unsafe extern "sysv64" fn $name(instance:InstancePtr,owner:u64,$($arg:u64),*)->OperationResult {
            // SAFETY: all operands are live in the active frame.
            let c=unsafe{calls(instance)};
            let value=method(c,owner,$method,&[$($arg),*]).unwrap_or_else(|e|c.fail(e));
            OperationResult{value,exception:0}
        }
    }
}
op!(get, "get", key);
op!(has, "has", key);
op!(set, "set", key, value);
op!(add, "add", key);
op!(delete, "delete", key);
op!(clear_generic, "clear");

unsafe extern "sysv64" fn clear(instance: InstancePtr, owner: u64) -> u64 {
    // SAFETY: the void variant receives the same receiver as its generic counterpart.
    unsafe { clear_generic(instance, owner) }.exception
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    iterator::install(slots);
    slots[op::NEW_SET_FROM_DATA] = super::data::collection_from_data::<false> as *const ();
    slots[op::NEW_MAP_FROM_DATA] = super::data::collection_from_data::<true> as *const ();
    slots[op::NEW_MAP] = new::<true> as *const ();
    slots[op::RESERVE_TABLE_CAPACITY] = reserve as *const ();
    slots[op::NEW_SET] = new::<false> as *const ();
    slots[op::MAP_GET] = get as *const ();
    slots[op::MAP_HAS] = has as *const ();
    slots[op::MAP_SET] = set as *const ();
    slots[op::SET_ADD] = add as *const ();
    slots[op::MAP_DELETE] = delete as *const ();
    slots[op::SET_DELETE] = delete as *const ();
    slots[op::MAP_CLEAR] = clear as *const ();
    slots[op::SET_CLEAR] = clear as *const ();
    slots[op::TRY_NEW_SET_FROM_ITERABLE] = from_iterable::<false, true> as *const ();
    slots[op::TRY_NEW_MAP_FROM_ENTRIES] = from_iterable::<true, true> as *const ();
    slots[op::NEW_SET_FROM_ITERABLE] = from_iterable::<false, false> as *const ();
    slots[op::NEW_MAP_FROM_ENTRIES] = from_iterable::<true, false> as *const ();
    slots[op::MAP_CLEAR_GENERIC] = clear_generic as *const ();
    slots[op::SET_CLEAR_GENERIC] = clear_generic as *const ();
    slots[op::HASH_STRING_IMPL] = hash_impl as *const ();
}

#[cfg(test)]
mod tests {
    use super::super::{tests::fixture, Value};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn map_keeps_values_across_growth_and_collection() {
        fixture(
            "(m:Map<unknown,unknown>|null,k:unknown,v:unknown,write:boolean){
            if(m===null)return new Map();
            if(write)m.set(k,v);
            return m.get(k);
        }",
            |m, f| {
                // SAFETY: all probes are against live wide-key tables.
                unsafe {
                    let map = m
                        .call(
                            f,
                            &[Value::NULL, Value::NULL, Value::NULL, Value::boolean(false)],
                        )
                        .unwrap();
                    for i in 0..96 {
                        let v = m.string(&format!("value {i}")).unwrap();
                        let got = m
                            .call(
                                f,
                                &[
                                    map.clone(),
                                    Value::number(i as f64),
                                    v,
                                    Value::boolean(true),
                                ],
                            )
                            .unwrap();
                        assert_eq!(m.text(&got).unwrap(), format!("value {i}"));
                    }
                    m.collect(true);
                    for i in 0..96 {
                        let got = m
                            .call(
                                f,
                                &[
                                    map.clone(),
                                    Value::number(i as f64),
                                    Value::NULL,
                                    Value::boolean(false),
                                ],
                            )
                            .unwrap();
                        assert_eq!(m.text(&got).unwrap(), format!("value {i}"));
                    }
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn map_and_set_keep_boxed_keys_and_values() {
        let source = "(k:unknown,v:unknown){
            const m=new Map();const s=new Set();
            m.set(k,v);s.add(k);
            if(!m.has(k)||!s.has(k)||m.size!==1||s.size!==1)return null;
            return m.get(k);
        }";
        fixture(source, |m, f| {
            for key in [
                Value::number(11.),
                m.string("alpha").unwrap(),
                m.object(&[]).unwrap(),
            ] {
                let value = m.string("held").unwrap();
                // SAFETY: all probes are against live wide-key tables with a single entry.
                let result = unsafe { m.call(f, &[key, value]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "held");
            }
        });
    }
}
