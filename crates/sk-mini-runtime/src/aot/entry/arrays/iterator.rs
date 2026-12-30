use super::super::{collections, descriptors, errors, objects, typed, Header, Instance};
use super::{
    access, calls, enc_bool, enc_i32, make, Array, Calls, NativeCell, RuntimeTable, UNDEF,
};
#[cfg(test)]
use crate::aot::abi::op;
use crate::aot::abi::{class, js, ty};
use crate::aot::cell::Words;

const ARRAY_ITERATOR_PROTOTYPE: u32 = js::ARRAY_ITERATOR_PROTOTYPE;
pub(in crate::aot::entry) const ARRAY_ITERATOR_NEXT: u32 = js::ARRAY_ITERATOR_PROTO_NEXT;
const ARRAY_ITERATOR_TAG: u32 = js::ARRAY_ITERATOR_PROTO_SYMBOL_TO_STRING_TAG;
pub(in crate::aot::entry) const ITERATOR_PROTOTYPE: u32 = js::ITERATOR_PROTOTYPE;
pub(in crate::aot::entry) const ITERATOR_IDENTITY: u32 = js::ITERATOR_PROTO_SYMBOL_ITERATOR;
const ARRAY_ITERATOR_CLASS: u32 = class::ARRAY_ITERATOR;
pub(super) const KEYS: u32 = 0;
pub(super) const VALUES: u32 = 1;
pub(super) const ENTRIES: u32 = 2;

pub(in crate::aot::entry) struct ProtocolIterator {
    pub(in crate::aot::entry) object: u64,
    pub(in crate::aot::entry) next: u64,
}

impl ProtocolIterator {
    pub(in crate::aot::entry) fn open(
        c: &mut Calls<'_>,
        source: u64,
    ) -> Result<Option<Self>, String> {
        Self::from_iterable(c, source)?
            .map(|object| Self::direct(c, object))
            .transpose()
    }

    pub(in crate::aot::entry) fn from_iterable(
        c: &mut Calls<'_>,
        source: u64,
    ) -> Result<Option<u64>, String> {
        let symbol = c.bindings.intrinsics[&js::SYMBOL_ITERATOR].bits;
        let key = descriptors::property_key(c, symbol)?;
        let method = if let Some(method) = objects::get(c, source, key)? {
            method
        } else if let Some(&NativeCell::Host(_, h)) = c.vm.native_cell(source)
            && typed::view(c, source).is_none()
        {
            if let Some(method) = c.vm.host_property(Some(h), "\0s0")? {
                c.bindings.wrap(c.vm, method)?
            } else if c.vm.items(h).is_some() {
                c.bindings.intrinsics[&js::ARRAY_PROTO_VALUES].bits
            } else {
                return Ok(None);
            }
        } else {
            return Ok(None);
        };
        if matches!(method, UNDEF | super::NULL) {
            return Ok(None);
        }
        c.host_call(method, source, &[]).map(Some)
    }

    pub(in crate::aot::entry) fn direct(c: &mut Calls<'_>, object: u64) -> Result<Self, String> {
        let record = Self::get_direct(c, object)?;
        if !c.callable(record.next) {
            return Err("Expected an iterator with a callable next method.".into());
        }
        Ok(record)
    }

    pub(in crate::aot::entry) fn get_direct(
        c: &mut Calls<'_>,
        object: u64,
    ) -> Result<Self, String> {
        if !super::super::numbers::is_object(c, object) {
            return Err("Expected an object from the iterator method.".into());
        }
        let key = c.layout.intern(&c.image, "next")?;
        let next = objects::get(c, object, key)?.unwrap_or(UNDEF);
        Ok(Self { object, next })
    }

    pub(in crate::aot::entry) fn call_return(
        c: &mut Calls<'_>,
        object: u64,
    ) -> Result<Option<u64>, String> {
        let key = c.layout.intern(&c.image, "return")?;
        match objects::get(c, object, key)? {
            None | Some(UNDEF | super::NULL) => Ok(None),
            Some(method) => c.host_call(method, object, &[]).map(Some),
        }
    }

    pub(in crate::aot::entry) fn close(&self, c: &mut Calls<'_>) -> Result<(), String> {
        if let Some(value) = Self::call_return(c, self.object)?
            && !super::super::numbers::is_object(c, value)
        {
            return Err("Iterator.return must return an object.".into());
        }
        Ok(())
    }

    pub(in crate::aot::entry) fn step(&self, c: &mut Calls<'_>) -> Result<Option<u64>, String> {
        if self.next == c.bindings.intrinsics[&ARRAY_ITERATOR_NEXT].bits {
            return array_step(c, self.object);
        }
        if let Some(cell @ NativeCell::Object(o)) = c.vm.native_cell(self.object)
            && collections::is_iterator(cell)
        {
            let id = if Header::kind(o[0]) == ty::JS_MAP_ITERATOR {
                js::MAP_ITERATOR_PROTO_NEXT
            } else {
                js::SET_ITERATOR_PROTO_NEXT
            };
            if self.next == c.bindings.intrinsics[&id].bits {
                return collections::step(c, self.object);
            }
        }
        let Some(record) = self.step_result(c)? else {
            return Ok(None);
        };
        let value = c.layout.intern(&c.image, "value")?;
        Ok(Some(objects::get(c, record, value)?.unwrap_or(UNDEF)))
    }

    pub(in crate::aot::entry) fn step_result(
        &self,
        c: &mut Calls<'_>,
    ) -> Result<Option<u64>, String> {
        let record = c.host_call(self.next, self.object, &[])?;
        if !super::super::numbers::is_object(c, record) {
            return Err("Iterator.next must return an object.".into());
        }
        let done = c.layout.intern(&c.image, "done")?;
        if objects::get(c, record, done)?.is_some_and(|v| c.truthy(v)) {
            return Ok(None);
        }
        Ok(Some(record))
    }

    pub(in crate::aot::entry) fn close_after_error(&self, c: &mut Calls<'_>) {
        let original = errors::take_exception(c).ok();
        let _ = self.close(c);
        let _ = errors::take_exception(c);
        if let Some(value) = original {
            errors::throw(c, value);
        }
    }

    pub(in crate::aot::entry) fn collect(
        &self,
        c: &mut Calls<'_>,
        limit: usize,
    ) -> Result<Vec<u64>, String> {
        let mut values = Vec::new();
        while values.len() < limit {
            let Some(value) = self.step(c)? else {
                return Ok(values);
            };
            if values.len() >= 1_000_000 {
                self.close_after_error(c);
                return Err("Iterable exceeds the mini array budget.".into());
            }
            values.push(value);
        }
        self.close(c)?;
        Ok(values)
    }
}

impl Instance<'_> {
    pub(in crate::aot::entry) fn bind_array_iterators(&mut self) -> Result<(), String> {
        let parent = self.bindings.intrinsics[&ITERATOR_PROTOTYPE].bits;
        let prototype = self.object(&[])?;
        self.vm
            .native_cells
            .prototypes
            .insert(prototype.bits, parent);
        self.bindings
            .intrinsics
            .insert(ARRAY_ITERATOR_PROTOTYPE, prototype);
        for id in [ARRAY_ITERATOR_NEXT, ITERATOR_IDENTITY] {
            let function = self.native_function(false, crate::engine::U)?;
            self.bindings.intrinsics.insert(id, function);
        }
        self.member(ARRAY_ITERATOR_PROTOTYPE, "next", ARRAY_ITERATOR_NEXT)?;
        let tag = self.string("Array Iterator")?;
        self.bindings.intrinsics.insert(ARRAY_ITERATOR_TAG, tag);
        for (holder, symbol, member, attributes) in [
            (
                ITERATOR_PROTOTYPE,
                js::SYMBOL_ITERATOR,
                ITERATOR_IDENTITY,
                5,
            ),
            (
                ARRAY_ITERATOR_PROTOTYPE,
                js::SYMBOL_TO_STRING_TAG,
                ARRAY_ITERATOR_TAG,
                4,
            ),
        ] {
            self.iterator_symbol(holder, symbol, member, attributes)?;
        }
        Ok(())
    }

    pub(in crate::aot::entry) fn iterator_symbol(
        &mut self,
        holder: u32,
        symbol: u32,
        member: u32,
        attributes: u8,
    ) -> Result<(), String> {
        let base = self.bindings.intrinsics[&holder].bits;
        let value = self.bindings.intrinsics[&member].bits;
        let Some(NativeCell::Symbol(words)) =
            self.vm.native_cell(self.bindings.intrinsics[&symbol].bits)
        else {
            return Err("Missing well-known AOT iterator symbol.".into());
        };
        let key = words[9] as u32;
        let registry = &mut self.vm.native_cells;
        registry.members.entry(base).or_default().insert(key, value);
        registry.added_keys.entry(base).or_default().push(key);
        registry
            .descriptors
            .entry(base)
            .or_default()
            .insert(key, attributes);
        Ok(())
    }
}

pub(in crate::aot::entry) fn create(
    c: &mut Calls<'_>,
    source: u64,
    kind: u32,
) -> Result<u64, String> {
    if c.vm.native_cell(source).is_none() {
        return Err("Array iterator requires an object receiver.".into());
    }
    if kind > ENTRIES {
        return Err("Invalid array iterator kind.".into());
    }
    // JSArrayIterator stores three boxed internal fields after the object header.
    let header = c.layout.object(Some(ARRAY_ITERATOR_CLASS), vec![], &[])?[0];
    let mut words = Words::new(5);
    words[0] = Header::with_kind(header, ty::JS_ARRAY_ITERATOR);
    words[2..].copy_from_slice(&[enc_i32(0), source, enc_i32(kind as i32)]);
    let bits = c.vm.alloc_native(NativeCell::Object(words))?.bits;
    c.vm.native_cells
        .prototypes
        .insert(bits, c.bindings.intrinsics[&ARRAY_ITERATOR_PROTOTYPE].bits);
    Ok(bits)
}

fn is_array_iterator(cell: &NativeCell) -> bool {
    matches!(cell, NativeCell::Object(words) if words.len() == 5 && Header::kind(words[0]) == ty::JS_ARRAY_ITERATOR)
}

fn array_step(c: &mut Calls<'_>, receiver: u64) -> Result<Option<u64>, String> {
    let Some(NativeCell::Object(words)) =
        c.vm.native_cell(receiver).filter(|v| is_array_iterator(v))
    else {
        return Err("Array iterator next requires an array iterator.".into());
    };
    let (index, source, kind) = (words[2] as i32, words[3], words[4] as u32);
    if index < 0 {
        return Ok(None);
    }
    let len = if let Some(handle) = typed::view(c, source) {
        typed::checked_length(c, handle)?
    } else {
        access::length(c, source)?
    };
    let done = index as usize >= len;
    let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(receiver) else {
        return Err("Missing array iterator.".into());
    };
    words[2] = enc_i32(if done { -1 } else { index + 1 });
    if done {
        words[3] = UNDEF;
        return Ok(None);
    }
    if kind == KEYS {
        return Ok(Some(enc_i32(index)));
    }
    let value = access::element(c, source, index as usize, false)?;
    Ok(Some(match kind {
        VALUES => value,
        ENTRIES => make(c, Array::new(&[enc_i32(index), value])?)?,
        _ => return Err("Invalid array iterator kind.".into()),
    }))
}

pub(in crate::aot::entry) fn next(c: &mut Calls<'_>, receiver: u64) -> Result<u64, String> {
    let value = array_step(c, receiver)?;
    iterator_result(c, value)
}

pub(in crate::aot::entry) fn iterator_result(
    c: &mut Calls<'_>,
    value: Option<u64>,
) -> Result<u64, String> {
    let words = c.layout.object(None, vec![], &[])?;
    let result = c.vm.alloc_native(NativeCell::Object(words))?.bits;
    for (name, bits) in [
        ("value", value.unwrap_or(UNDEF)),
        ("done", enc_bool(value.is_none())),
    ] {
        let key = c.layout.intern(&c.image, name)?;
        objects::store(c, result, key, bits)?;
    }
    Ok(result)
}

#[repr(C)]
pub(super) struct StepResult {
    done: u64,
    value: u64,
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn straight_step(
    instance: *const *const RuntimeTable,
    receiver: u64,
) -> StepResult {
    // SAFETY: the stub keeps the iterator and its owning instance live for this call.
    let c = unsafe { calls(instance) };
    let value = array_step(c, receiver).unwrap_or_else(|error| {
        c.fail(error);
        None
    });
    StepResult {
        done: enc_bool(value.is_none()),
        value: value.unwrap_or(UNDEF),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::{arrays::tests::elements, tests::fixture, Value};
    use redjs::webapi::util::{FALSE, NULL, TRUE};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_iterator_reads_live_length_until_done() {
        fixture(
            "(a:unknown[], k:string) { const i = a[k](); const one = i.next(); a.push(9); const two = i.next(); const end = i.next(); a.push(7); return [one.value, one.done, two.value, two.done, end.value, end.done, i.next().done]; }",
            |m, f| {
                for (name, first, second) in [
                    ("values", UNDEF, enc_i32(9)),
                    ("keys", enc_i32(0), enc_i32(1)),
                ] {
                    let sparse =
                        m.vm.alloc_native(NativeCell::Array(Array::new(&[0]).unwrap()))
                            .unwrap();
                    let key = m.string(name).unwrap();
                    // SAFETY: this entry appends integers to a rooted array and reads iterator results.
                    let result = unsafe { m.call(f, &[sparse, key]) }.unwrap();
                    assert_eq!(
                        elements(m, &result),
                        [first, FALSE, second, FALSE, UNDEF, TRUE, TRUE]
                    );
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_iterator_entries_spread_from_current_index() {
        fixture(
            "(a:unknown[], k:string) { const i = a[k](); const first = i.next(); return [first.value, ...i]; }",
            |m, f| {
                let a = m.array(&[Value::NULL, Value::number(2.)]).unwrap();
                let key = m.string("entries").unwrap();
                // SAFETY: this entry only iterates a boxed array and spreads its remaining entries.
                let result = unsafe { m.call(f, &[a, key]) }.unwrap();
                m.collect(true);
                let words = elements(m, &result);
                assert_eq!(words.len(), 2);
                for (index, value) in [(0, NULL), (1, enc_i32(2))] {
                    let Some(NativeCell::Array(pair)) = m.vm.native_cell(words[index]) else {
                        panic!("Missing entry");
                    };
                    assert_eq!(
                        pair.elements().collect::<Vec<_>>(),
                        [enc_i32(index as i32), value]
                    );
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_iterator_symbol_alias_and_source_lifetime() {
        fixture(
            "(a:unknown[]) { const i = a[Symbol.iterator](); return [i === i[Symbol.iterator](), a.values === a[Symbol.iterator], i.next().value]; }",
            |m, f| {
                let a = m.array(&[Value::NULL]).unwrap();
                // SAFETY: iterator identity checks and one read from a rooted boxed array.
                let result = unsafe { m.call(f, &[a]) }.unwrap();
                assert_eq!(elements(m, &result), [TRUE, TRUE, NULL]);
            },
        );
        fixture("(a:unknown[]) { return a.entries(); }", |m, f| {
            assert!(m.image.uses(op::NEW_ARRAY_ITERATOR));
            let a = m.array(&[Value::NULL]).unwrap();
            let address = a.bits;
            // SAFETY: the source belongs to this image and stays rooted throughout creation.
            let iterator = unsafe { m.call(f, &[a]) }.unwrap();
            m.collect(true);
            assert!(m
                .vm
                .native_cell(iterator.bits)
                .is_some_and(is_array_iterator));
            assert!(m.vm.native_cell(address).is_some());
            drop(iterator);
            m.collect(true);
            assert!(m.vm.native_cell(address).is_none());
        });
    }
}
