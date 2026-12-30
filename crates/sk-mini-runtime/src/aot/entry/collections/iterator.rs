use super::super::{arrays, Array, Header, Instance};
use super::{
    calls, columns, enc_bool, enc_i32, storage, Calls, InstancePtr, NativeCell, Words, ENTRY_COUNT,
    UNDEF,
};
use crate::aot::abi::{class, js, op, ty};

const SENTINEL: usize = if cfg!(unix) { 0x9c60 / 8 } else { 0x9c50 / 8 };
const WALKED: u64 = 0x20 << 40;
const REPLACED: u64 = 1 << 56;
const CLEARED: u64 = 2 << 56;

impl Instance<'_> {
    pub(in crate::aot::entry) fn bind_collection_iterators(&mut self) -> Result<(), String> {
        // The native next stub compares the storage field with VM::orderedHashTableSentinel.
        static CLOSED: [u64; 2] = [0; 2];
        self.layout.vm[SENTINEL] = CLOSED.as_ptr() as u64;
        for (prototype, next, tag_id, name) in [
            (
                js::MAP_ITERATOR_PROTOTYPE,
                js::MAP_ITERATOR_PROTO_NEXT,
                js::MAP_ITERATOR_PROTO_SYMBOL_TO_STRING_TAG,
                "Map Iterator",
            ),
            (
                js::SET_ITERATOR_PROTOTYPE,
                js::SET_ITERATOR_PROTO_NEXT,
                js::SET_ITERATOR_PROTO_SYMBOL_TO_STRING_TAG,
                "Set Iterator",
            ),
        ] {
            let object = self.object(&[])?;
            let parent = self.bindings.intrinsics[&arrays::ITERATOR_PROTOTYPE].bits;
            self.vm.native_cells.prototypes.insert(object.bits, parent);
            self.bindings.intrinsics.insert(prototype, object);
            let function = self.native_function(false, crate::engine::U)?;
            self.bindings.intrinsics.insert(next, function);
            self.member(prototype, "next", next)?;
            let tag = self.string(name)?;
            self.bindings.intrinsics.insert(tag_id, tag);
            self.iterator_symbol(prototype, js::SYMBOL_TO_STRING_TAG, tag_id, 4)?;
        }
        Ok(())
    }
}

fn create(c: &mut Calls<'_>, owner: u64, map: bool, kind: u32) -> Result<u64, String> {
    let (actual, table) = storage(c, owner)?;
    if actual != map || kind > 2 {
        return Err("Invalid Map or Set iterator receiver.".into());
    }
    let (class, tag, prototype) = if map {
        (
            class::MAP_ITERATOR,
            ty::JS_MAP_ITERATOR,
            js::MAP_ITERATOR_PROTOTYPE,
        )
    } else {
        (
            class::SET_ITERATOR,
            ty::JS_SET_ITERATOR,
            js::SET_ITERATOR_PROTOTYPE,
        )
    };
    let header = c.layout.object(Some(class), vec![], &[])?[0];
    let mut words = Words::new(6);
    words[0] = Header::with_kind(header, tag);
    words[2..].copy_from_slice(&[enc_i32(0), owner, table, enc_i32(kind as i32)]);
    let bits = c.vm.alloc_native(NativeCell::Object(words))?.bits;
    c.vm.native_cells
        .prototypes
        .insert(bits, c.bindings.intrinsics[&prototype].bits);
    Ok(bits)
}

pub(in crate::aot::entry) fn is_iterator(cell: &NativeCell) -> bool {
    matches!(cell, NativeCell::Object(o) if o.len() == 6 && matches!(Header::kind(o[0]), ty::JS_MAP_ITERATOR | ty::JS_SET_ITERATOR))
}

// An iterator can still point at an obsolete table. Keep its successor and
// the removed positions so unvisited entries survive deletion and compaction.
pub(super) fn replace_table(
    c: &mut Calls<'_>,
    old: u64,
    new: u64,
    entries: &[(u64, u64)],
) -> Result<(), String> {
    let Some(NativeCell::CompactTable(t, start)) = c.vm.native_cell_mut(old) else {
        return Err(super::INVALID.into());
    };
    if t[2] & WALKED == 0 {
        return Ok(());
    }
    let used = t[1] as u32 as usize;
    let mut removed = 0;
    for i in 0..used {
        let key = t[*start + i];
        if key == 0 || entries.get(i - removed).is_none_or(|p| p.0 != key) {
            t[3 + removed] = enc_i32(i as i32);
            removed += 1;
        }
    }
    t[3 + removed..].fill(0);
    t[1] = new;
    t[2] = if new == 0 {
        CLEARED
    } else {
        REPLACED | removed as u64
    };
    *start = 1;
    if let Some(NativeCell::CompactTable(t, _)) = c.vm.native_cell_mut(new) {
        t[2] |= WALKED;
    }
    Ok(())
}

fn entry(
    c: &mut Calls<'_>,
    owner: u64,
    mut table: u64,
    mut at: usize,
) -> Result<Option<(usize, u64, u64)>, String> {
    let (_, current) = storage(c, owner)?;
    while table != current && at != 0 {
        if matches!(table, 0 | redjs::webapi::util::NULL) {
            at = 0;
            break;
        }
        let Some(NativeCell::CompactTable(t, _)) = c.vm.native_cell(table) else {
            return Err(super::INVALID.into());
        };
        if t[2] == CLEARED {
            at = 0;
            break;
        }
        if t[2] >> 56 != 1 {
            return Err(super::INVALID.into());
        }
        let deleted = &t[3..3 + t[2] as u32 as usize];
        at -= deleted.partition_point(|&i| (i as u32 as usize) < at);
        table = t[1];
    }
    if let Some(NativeCell::CompactTable(t, _)) = c.vm.native_cell_mut(current) {
        t[2] |= WALKED;
    }
    let (_, keys, values) = columns(c, owner)?;
    Ok((at..keys.len())
        .find(|&i| keys[i] != 0)
        .map(|i| (i, keys[i], values[i])))
}

fn advance(c: &mut Calls<'_>, receiver: u64) -> Result<Option<(u32, u64, u64)>, String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell(receiver).filter(|v| is_iterator(v)) else {
        return Err("Expected a Map or Set iterator.".into());
    };
    let (at, owner, table, kind) = (o[2] as u32, o[3], o[4], o[5] as u32);
    let closed = c.layout.vm[SENTINEL];
    if table == closed {
        return Ok(None);
    }
    let item = entry(c, owner, table, at as usize)?;
    let (_, current) = storage(c, owner)?;
    let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(receiver) else {
        return Err("Missing collection iterator.".into());
    };
    let Some((index, key, value)) = item else {
        o[4] = closed;
        return Ok(None);
    };
    o[2] = enc_i32(index as i32 + 1);
    o[4] = current;
    Ok(Some((kind, key, value)))
}

pub(in crate::aot::entry) fn for_each(
    c: &mut Calls<'_>,
    owner: u64,
    map: bool,
    args: &[u64],
) -> Result<u64, String> {
    let callback = args.first().copied().unwrap_or(UNDEF);
    let this = args.get(1).copied().unwrap_or(UNDEF);
    if !c.callable(callback) {
        return Err("Collection.forEach needs a callback.".into());
    }
    let iter = create(c, owner, map, 2)?;
    c.with_callbacks(|c| {
        while let Some((_, key, value)) = advance(c, iter)? {
            c.host_call(callback, this, &[if map { value } else { key }, key, owner])?;
            c.between_callbacks(std::iter::empty());
        }
        Ok(UNDEF)
    })
}

pub(in crate::aot::entry) fn step(c: &mut Calls<'_>, receiver: u64) -> Result<Option<u64>, String> {
    let Some((kind, key, value)) = advance(c, receiver)? else {
        return Ok(None);
    };
    let value = match kind {
        0 => key,
        1 => value,
        2 => {
            c.vm.alloc_native(NativeCell::Array(Array::new(&[key, value])?))?
                .bits
        }
        _ => return Err("Invalid collection iterator kind.".into()),
    };
    Ok(Some(value))
}

pub(in crate::aot::entry) fn iterator_call(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
) -> Result<u64, String> {
    match id {
        js::MAP_ITERATOR_PROTO_NEXT | js::SET_ITERATOR_PROTO_NEXT => {
            let tag = if id == js::MAP_ITERATOR_PROTO_NEXT {
                ty::JS_MAP_ITERATOR
            } else {
                ty::JS_SET_ITERATOR
            };
            if !matches!(c.vm.native_cell(receiver), Some(NativeCell::Object(o)) if Header::kind(o[0]) == tag)
            {
                return Err("Incompatible collection iterator receiver.".into());
            }
            let value = step(c, receiver)?;
            arrays::iterator_result(c, value)
        }
        js::MAP_PROTO_ENTRIES | js::MAP_PROTO_SYMBOL_ITERATOR => create(c, receiver, true, 2),
        js::MAP_PROTO_KEYS => create(c, receiver, true, 0),
        js::MAP_PROTO_VALUES => create(c, receiver, true, 1),
        js::SET_PROTO_ENTRIES => create(c, receiver, false, 2),
        js::SET_PROTO_KEYS | js::SET_PROTO_VALUES | js::SET_PROTO_SYMBOL_ITERATOR => {
            create(c, receiver, false, 1)
        }
        _ => Err("Unknown collection iterator method.".into()),
    }
}

#[skathi_macros::aot_fn]
unsafe fn new<const IS_MAP: bool>(instance: InstancePtr, owner: u64, kind: u32) -> u64 {
    // SAFETY: the allocating stub keeps the source collection live.
    let c = unsafe { calls(instance) };
    create(c, owner, IS_MAP, kind).unwrap_or_else(|e| c.fail(e))
}

#[repr(C)]
struct Pair(u64, u64);

#[skathi_macros::aot_fn]
unsafe fn next<const IS_MAP: bool>(
    instance: InstancePtr,
    owner: u64,
    table: u64,
    at: u32,
    results: *mut u64,
) -> Pair {
    // SAFETY: the active image owns both the collection and scratch slots.
    let c = unsafe { calls(instance) };
    let item = entry(c, owner, table, at as usize).unwrap_or_else(|e| {
        c.fail(e);
        None
    });
    let (index, key, value) = item.unwrap_or((0, UNDEF, UNDEF));
    // SAFETY: MapNext reserves two result words, SetNext one.
    unsafe {
        results.write(key);
        if IS_MAP {
            results.add(1).write(value);
        }
    }
    Pair(u64::from(item.is_some()), index as u64)
}

#[skathi_macros::aot_fn]
unsafe fn next_set(instance: InstancePtr, receiver: u64) -> u64 {
    // SAFETY: the caller holds this Set iterator during the step.
    let c = unsafe { calls(instance) };
    advance(c, receiver)
        .unwrap_or_else(|e| {
            c.fail(e);
            None
        })
        .map_or(c.layout.vm[SENTINEL], |(_, key, _)| key)
}

#[skathi_macros::aot_fn]
unsafe fn straight_step(instance: InstancePtr, receiver: u64) -> Pair {
    // SAFETY: the caller holds this iterator during the step.
    let c = unsafe { calls(instance) };
    let item = step(c, receiver).unwrap_or_else(|e| {
        c.fail(e);
        None
    });
    Pair(enc_bool(item.is_none()), item.unwrap_or(UNDEF))
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::NEXT_SET_ELEMENT] = next_set as *const ();
    slots[op::NEW_MAP_ITERATOR] = new::<true> as *const ();
    slots[op::NEW_SET_ITERATOR] = new::<false> as *const ();
    slots[op::MAP_NEXT] = next::<true> as *const ();
    slots[op::SET_NEXT] = next::<false> as *const ();
    slots[op::STRAIGHT_STEP_MAP_ITERATOR] = straight_step as *const ();
    slots[op::STRAIGHT_STEP_SET_ITERATOR] = straight_step as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::{tests::fixture, Value};
    use redjs::webapi::util::TRUE;

    fn numbers(m: &mut Instance<'_>) -> Value {
        m.array(&[Value::number(3.), Value::number(4.), Value::number(3.)])
            .unwrap()
    }

    fn elements(m: &Instance<'_>, bits: u64) -> Vec<u64> {
        let Some(NativeCell::Array(a)) = m.vm.native_cell(bits) else {
            panic!("Expected an array result");
        };
        a.elements().collect()
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_collection_iterator_for_of_opaque_set() {
        fixture(
            "(xs:Set<number> | null, items:number[]) { if(xs===null) return new Set(items); let sum = 0; for(const t of xs) sum+=t; return sum; }",
            |m, f| {
                assert!(m.image.uses(op::NEXT_SET_ELEMENT) && m.image.uses(op::SET_NEXT));
                let input = numbers(m);
                // SAFETY: the two branches create and then iterate a live Set of integers.
                let set = unsafe { m.call(f, &[Value::NULL,input]) }.unwrap();
                m.collect(true);
                // SAFETY: the Set is still rooted and the second argument is never read.
                let sum = unsafe { m.call(f, &[set,Value::UNDEFINED]) }.unwrap();
                assert_eq!(sum.as_number(), Some(7.));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_collection_iterator_set_mutations() {
        fixture(
            "(xs:number[], k:string) { const s = new Set(xs); const i=s[k](); const first = i.next().value; s.delete(first); s.add(7); return [first,...i]; }",
            |m, f| {
                for method in ["values","keys"] {
                    let input = numbers(m);
                    let key = m.string(method).unwrap();
                    // SAFETY: both key aliases create an iterator over a local Set of integers.
                    let result = unsafe { m.call(f, &[input,key]) }.unwrap();
                    assert_eq!(elements(m,result.bits),[enc_i32(3),enc_i32(4),enc_i32(7)]);
                }
            },
        );
        fixture(
            "(xs:number[]) { const s = new Set(xs); const i = s.values(); const a = i.next(); s.clear(); s.add(9); const b=i.next(); const e=i.next(); s.add(10); return [a.value, b.value, e.done, i.next().done]; }",
            |m,f| {
                let input=numbers(m);
                // SAFETY: the only mutations clear and repopulate the same local Set.
                let result = unsafe {m.call(f,&[input])}.unwrap();
                assert_eq!(elements(m,result.bits),[enc_i32(3),enc_i32(9),TRUE,TRUE]);
            }
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_collection_iterator_map_entries() {
        fixture(
            "(xs:[number,number][], k:string) { const m = new Map(xs); const i=m[k](); const first=i.next().value; return [first,...i]; }",
            |m,f| {
                let a = m.array(&[Value::number(1.),Value::number(2.)]).unwrap();
                let b = m.array(&[Value::number(3.),Value::number(4.)]).unwrap();
                let pairs = m.array(&[a,b]).unwrap();
                for name in ["keys","values","entries"] {
                    let key=m.string(name).unwrap();
                    // SAFETY: both rooted pairs contain two integer entries and the argument selects a Map method.
                    let result = unsafe {m.call(f,&[pairs.clone(),key])}.unwrap();
                    m.collect(true);
                    let out=elements(m,result.bits);
                    match name {
                        "keys" => assert_eq!(out,[enc_i32(1),enc_i32(3)]),
                        "values" => assert_eq!(out,[enc_i32(2),enc_i32(4)]),
                        _ => {
                            assert_eq!(out.len(),2);
                            assert_eq!(elements(m,out[0]),[enc_i32(1),enc_i32(2)]);
                            assert_eq!(elements(m,out[1]),[enc_i32(3),enc_i32(4)]);
                        }
                    }
                }
            }
        );
    }
}
