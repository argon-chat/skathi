use super::*;
use crate::aot::closure::ClosureInfo;

// DirectArguments has a JSObject prefix, descriptor pointer, callee, length/capacity and map pointer.
const CALLEE: usize = 3;
const LENGTH: usize = 4;
const MAP: usize = 5;
const SLOTS: usize = 6;

fn capacity(words: &Words) -> usize {
    (words[LENGTH] >> 32) as usize
}

fn flag(words: &Words, index: usize) -> (usize, u64) {
    (SLOTS + capacity(words) + index / 8, 1 << (index % 8 * 8))
}

pub(in crate::aot::entry) fn mapped_slot(c: &Calls<'_>, words: &Words, key: u32) -> Option<usize> {
    if Header::kind(words[0]) != ty::DIRECT_ARGUMENTS {
        return None;
    }
    let index = objects::index(c, key)?;
    if index >= words[LENGTH] as u32 as usize {
        return None;
    }
    let (word, mask) = flag(words, index);
    (words[word] & mask == 0).then_some(SLOTS + index)
}

pub(in crate::aot::entry) fn detach(c: &mut Calls<'_>, base: u64, key: u32, value: Option<u64>) {
    if let Some(NativeCell::Object(words)) = c.vm.native_cell(base)
        && let Some(slot) = mapped_slot(c, words, key)
        && let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(base)
    {
        let (word, mask) = flag(words, slot - SLOTS);
        words[word] |= mask;
        if let Some(value) = value {
            words[slot] = value;
        }
        let current = words[slot];
        c.vm.native_cells
            .members
            .entry(base)
            .or_default()
            .insert(key, current);
        c.vm.native_store(base);
    }
}

pub(in crate::aot::entry) fn freeze(c: &mut Calls<'_>, base: u64) {
    let Some(NativeCell::Object(words)) = c.vm.native_cell(base) else {
        return;
    };
    if Header::kind(words[0]) != ty::DIRECT_ARGUMENTS {
        return;
    }
    let keys =
        c.vm.native_cells
            .added_keys
            .get(&base)
            .cloned()
            .unwrap_or_default();
    for key in keys {
        detach(c, base, key, None);
    }
}

pub(super) fn allocate(
    c: &mut Calls<'_>,
    callee: u64,
    count: usize,
    values: &[u64],
) -> Result<u64, String> {
    let flags = SLOTS + values.len();
    let mut words = Words::new(flags + count.div_ceil(8));
    let header = c.layout.object(None, vec![], &[])?[0];
    words[0] = Header::with_kind(header, ty::DIRECT_ARGUMENTS);
    words[CALLEE] = callee;
    words[LENGTH] = count as u64 | (values.len() as u64) << 32;
    // Non-null map makes the image consult the materialized length and indexed descriptors.
    words[MAP] = words.address() + (flags * 8) as u64;
    words[SLOTS..flags].copy_from_slice(values);
    let object = c.vm.alloc_native(NativeCell::Object(words))?.bits;
    let keys = (0..count)
        .map(|i| c.layout.intern(&c.image, &i.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    c.vm.native_cells.added_keys.insert(object, keys);
    Ok(object)
}

pub(super) fn formal_count(c: &Calls<'_>, callee: u64) -> Result<usize, String> {
    let Some(NativeCell::Closure(closure)) = c.vm.native_cell(callee) else {
        return Err("Expected a compiled function for mapped arguments.".into());
    };
    Ok(ClosureInfo::read(&c.image, closure.number())?.length)
}

#[skathi_macros::aot_fn]
unsafe fn create(
    instance: InstancePtr,
    callee: u64,
    count: u32,
    rest: u64,
    parameters: *const u64,
) -> OperationResult {
    // SAFETY: the image spills all formal parameters, including absent arguments.
    unsafe { from_frame(instance, Some(callee), count, rest, parameters) }
}

fn parameter(c: &mut Calls<'_>, base: u64, index: u32, value: Option<u64>) -> Result<u64, String> {
    let index = index as usize;
    let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(base) else {
        return Err("Expected a mapped arguments object.".into());
    };
    if Header::kind(words[0]) != ty::DIRECT_ARGUMENTS || index >= capacity(words) {
        return Err("Invalid mapped parameter index.".into());
    }
    if let Some(value) = value {
        words[SLOTS + index] = value;
        c.vm.native_store(base);
        Ok(value)
    } else {
        Ok(words[SLOTS + index])
    }
}

#[skathi_macros::aot_fn]
unsafe fn get(instance: InstancePtr, base: u64, index: u32) -> u64 {
    // SAFETY: the stub retains the arguments object through the slot read.
    let c = unsafe { calls(instance) };
    parameter(c, base, index, None).unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn set(instance: InstancePtr, base: u64, index: u32, value: u64) {
    // SAFETY: the stub retains the arguments object and boxed value through the store.
    let c = unsafe { calls(instance) };
    if let Err(e) = parameter(c, base, index, Some(value)) {
        c.fail(e);
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::CREATE_MAPPED_ARGUMENTS] = create as *const ();
    slots[op::GET_MAPPED_ARGUMENT] = get as *const ();
    slots[op::SET_MAPPED_ARGUMENT] = set as *const ();
}
