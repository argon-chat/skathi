use super::super::{intrinsics::ARRAY_PROTOTYPE, objects, typed};
use super::{
    calls, dec_f64, mutate, op, read, run, Calls, Kind, NativeCell, RuntimeTable, ENTRY_COUNT,
};
use crate::engine::V;

const INDEX_LIMIT: usize = i32::MAX as usize;

#[derive(Clone, Copy)]
enum Storage {
    Array(Kind),
    View { handle: V, kind: u32 },
}

#[derive(Clone, Copy)]
struct Sequence {
    address: u64,
    storage: Storage,
    length: usize,
}

impl Sequence {
    fn new(c: &Calls<'_>, address: u64) -> Option<Self> {
        let (storage, length) = if let Some(NativeCell::Array(a)) = c.vm.native_cell(address) {
            (Storage::Array(a.kind()), a.len())
        } else {
            let handle = typed::view(c, address)?;
            let kind = c.vm.aot_view_kind(handle)?;
            if matches!(kind, 10 | 11) {
                return None;
            }
            (Storage::View { handle, kind }, c.vm.typed_len(handle)?)
        };
        Some(Self {
            address,
            storage,
            length,
        })
    }

    fn writable(self, c: &Calls<'_>) -> bool {
        if let Storage::Array(_) = self.storage {
            let proto = c.bindings.intrinsics[&ARRAY_PROTOTYPE].bits;
            return read(c, self.address).is_ok_and(|array| array.allows_bulk_writes())
                && objects::parent(c, self.address) == proto
                && read(c, proto).is_ok_and(|array| array.len() == 0);
        }
        true
    }

    fn reserve(self, c: &mut Calls<'_>, end: usize) -> bool {
        end <= self.length || mutate(c, self.address, |a| a.reserve(end)).is_ok()
    }

    fn get(self, c: &Calls<'_>, index: usize) -> Option<u64> {
        match self.storage {
            Storage::Array(_) => read(c, self.address).ok()?.elements().nth(index),
            Storage::View { handle, .. } => c.vm.aot_typed_get(handle, index),
        }
    }

    fn put(self, c: &mut Calls<'_>, index: usize, value: u64) -> bool {
        match self.storage {
            Storage::Array(_) => {
                let Some(NativeCell::Array(a)) = c.vm.native_cell_mut(self.address) else {
                    return false;
                };
                a.put(index, value).is_ok()
            }
            Storage::View { handle, .. } => {
                let Some(n) = dec_f64(value) else {
                    return false;
                };
                c.vm.buffer_write(handle, index, n);
                true
            }
        }
    }
}

fn overlapping_views(c: &mut Calls<'_>, a: V, b: V) -> bool {
    if c.vm.buffer_get(a, "buffer") != c.vm.buffer_get(b, "buffer") {
        return false;
    }
    let (Some(a), Some(b)) = (c.vm.buffer_brand(a), c.vm.buffer_brand(b)) else {
        return true;
    };
    a.byte_offset < b.byte_offset + b.byte_length && b.byte_offset < a.byte_offset + a.byte_length
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Backward,
    Counted,
}

fn transfer(
    c: &mut Calls<'_>,
    direction: Direction,
    target: u64,
    source: u64,
    dst: usize,
    src: usize,
    count: usize,
) -> usize {
    if dst >= INDEX_LIMIT || src >= INDEX_LIMIT || count as isize <= 0 {
        return 0;
    }
    let (Some(to), Some(from)) = (Sequence::new(c, target), Sequence::new(c, source)) else {
        return 0;
    };
    if src >= from.length || !to.writable(c) {
        return 0;
    }
    let count = if direction == Direction::Backward {
        if dst >= to.length {
            return 0;
        }
        match (to.storage, from.storage) {
            (Storage::View { kind: a, .. }, Storage::View { kind: b, .. }) if a == b => {}
            (Storage::Array(Kind::Boxed), Storage::Array(_))
            | (Storage::Array(_), Storage::Array(Kind::Int32))
            | (Storage::Array(Kind::Double), Storage::Array(Kind::Double)) => {}
            _ => return 0,
        }
        count.min(src + 1).min(dst + 1)
    } else {
        let count = count
            .min(from.length - src)
            .min(INDEX_LIMIT - dst)
            .min(INDEX_LIMIT - src);
        match to.storage {
            Storage::Array(kind) => {
                if dst > to.length || !to.reserve(c, dst + count) {
                    return 0;
                }
                if kind == Kind::Int32
                    && let Storage::Array(source_kind) = from.storage
                {
                    let first = from.get(c, src).unwrap_or(0);
                    if let Some(NativeCell::Array(a)) = c.vm.native_cell_mut(target) {
                        a.prepare_copy(source_kind, first);
                    }
                }
                count
            }
            Storage::View { handle, kind } => {
                if let Storage::View {
                    handle: other,
                    kind: other_kind,
                } = from.storage
                    && kind != other_kind
                    && overlapping_views(c, handle, other)
                {
                    return 0;
                }
                count.min(to.length.saturating_sub(dst))
            }
        }
    };

    // These operations replace directional JS loops. A read may see the preceding write.
    let mut copied = 0;
    for i in 0..count {
        let (from_index, to_index) = if direction == Direction::Backward {
            (src - i, dst - i)
        } else {
            (src + i, dst + i)
        };
        let Some(value) = from.get(c, from_index) else {
            break;
        };
        if (value == 0 && direction != Direction::Counted) || !to.put(c, to_index, value) {
            break;
        }
        copied += 1;
    }
    if copied != 0 && matches!(to.storage, Storage::Array(_)) {
        c.vm.native_store(target);
    }
    copied
}

op!(word copy(c, target: u64, source: u64, dst: usize, src: usize, count: usize) {
    Ok(transfer(c, Direction::Forward, target, source, dst, src, count) as u64)
});

op!(word copy_down(c, target: u64, source: u64, dst: usize, src: usize, count: usize) {
    Ok(transfer(c, Direction::Backward, target, source, dst, src, count) as u64)
});

op!(word copy_counted(c, target: u64, source: u64, index: usize, count: usize) {
    Ok(transfer(c, Direction::Counted, target, source, index, index, count) as u64)
});

op!(word count_copyable(c, target: u64, source: u64, index: usize, count: usize, counted: usize) {
    if index >= INDEX_LIMIT || count as isize <= 0 {
        return Ok(0);
    }
    let Some(to) = Sequence::new(c, target) else { return Ok(0) };
    let Storage::Array(kind) = to.storage else { return Ok(0) };
    let Ok(from) = read(c, source) else { return Ok(0) };
    let source_kind = from.kind();
    if index > to.length || !to.writable(c) || (source_kind == Kind::Boxed && kind != Kind::Boxed) {
        return Ok(0);
    }
    let limit = count.min(from.len().saturating_sub(index));
    let present = if counted != 0 { limit } else {
        from.elements().skip(index).take(limit).take_while(|&v| v != 0).count()
    };
    if present == 0 || !to.reserve(c, index + present) {
        return Ok(0);
    }
    if kind == Kind::Int32 && source_kind == Kind::Double {
        mutate(c, target, |a| { a.widen_to_double(); Ok(()) })?;
    }
    Ok(present as u64)
});

op!(word fill(c, target: u64, value: u64, start: usize, count: usize) {
    if start >= INDEX_LIMIT || count as isize <= 0 || value == 0 {
        return Ok(0);
    }
    let Some(to) = Sequence::new(c, target) else { return Ok(0) };
    if !to.writable(c) {
        return Ok(0);
    }
    let count = count.min(INDEX_LIMIT - start);
    match to.storage {
        Storage::Array(_) => {
            let written = mutate(c, target, |a| Ok(a.fill_range(start, count, value)))?;
            if written != 0 {
                c.vm.native_store(target);
            }
            Ok(written as u64)
        }
        Storage::View { handle, .. } => {
            let Some(number) = dec_f64(value) else { return Ok(0) };
            let count = count.min(to.length.saturating_sub(start));
            c.vm.fill_typed(handle, start, start + count, number);
            Ok(count as u64)
        }
    }
});

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::COPY_ELEMENTS] = copy as *const ();
    slots[op::COPY_ELEMENTS_DOWN] = copy_down as *const ();
    slots[op::COUNT_COPYABLE_ELEMENTS] = count_copyable as *const ();
    slots[op::COPY_COUNTED_ELEMENTS] = copy_counted as *const ();
    slots[op::FILL_ELEMENTS] = fill as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        array::Array,
        entry::{callbacks, descriptors, tests::fixture},
        Value,
    };
    use redjs::webapi::util::{enc_f64, enc_i32, UNDEF};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn directional_copies_observe_stores_and_stop_before_holes() {
        fixture("() { return 0; }", |m, _| {
            let source =
                m.vm.alloc_native(NativeCell::Array(
                    Array::literal(
                        Kind::Double,
                        &[enc_f64(1.25), enc_f64(-0.), 0, enc_i32(42)],
                        4,
                    )
                    .unwrap(),
                ))
                .unwrap();
            let target =
                m.vm.alloc_native(NativeCell::Array(Array::holes(Kind::Int32, 0, 1).unwrap()))
                    .unwrap();
            let shared = m.array(&[1., 2., 3., 4.].map(Value::number)).unwrap();
            let text = m.string("kept").unwrap();
            let (src, dst, same) = (source.bits, target.bits, shared.bits);
            // SAFETY: this fixture keeps the instance pinned and the operands rooted through each call.
            unsafe { m.context() };
            callbacks::with_frame(&mut m.vm, |c| {
                // SAFETY: these are register-only operations on live native arrays.
                unsafe {
                    assert_eq!(
                        c.run_native(|p| count_copyable(p.cast(), dst, src, 0, 99, 0))?,
                        2
                    );
                    assert_eq!(read(c, dst)?.len(), 0);
                    assert_eq!(read(c, dst)?.kind(), Kind::Double);
                    assert_eq!(c.run_native(|p| copy_counted(p.cast(), dst, src, 0, 2))?, 2);
                    assert_eq!(
                        read(c, dst)?.elements().collect::<Vec<_>>(),
                        [enc_f64(1.25), enc_f64(-0.)]
                    );
                    assert_eq!(c.run_native(|p| copy(p.cast(), dst, src, 2, 1, 3))?, 1);
                    assert_eq!(read(c, dst)?.len(), 3);
                    assert_eq!(
                        c.run_native(|p| copy_down(p.cast(), same, src, 3, 3, 4))?,
                        1
                    );
                    assert_eq!(read(c, same)?.elements().last(), Some(enc_i32(42)));
                    assert_eq!(c.run_native(|p| copy(p.cast(), same, same, 1, 0, 3))?, 3);
                    assert!(read(c, same)?.elements().all(|v| v == enc_i32(1)));
                    assert_eq!(c.run_native(|p| fill(p.cast(), same, enc_i32(8), 3, 1))?, 1);
                    assert_eq!(
                        c.run_native(|p| copy_down(p.cast(), same, same, 2, 3, 4))?,
                        3
                    );
                    assert!(read(c, same)?.elements().all(|v| v == enc_i32(8)));
                    assert_eq!(c.run_native(|p| fill(p.cast(), dst, text.bits, 3, 3))?, 3);
                    assert_eq!(c.run_native(|p| copy(p.cast(), dst, src, 7, 0, 3))?, 0);
                    assert_eq!(
                        c.run_native(|p| copy(p.cast(), dst, src, 0, 0, usize::MAX))?,
                        0
                    );
                    assert_eq!(
                        c.run_native(|p| count_copyable(p.cast(), dst, src, 0, 4, 1))?,
                        4
                    );
                    descriptors::freeze(c, &[same])?;
                    assert_eq!(c.run_native(|p| fill(p.cast(), same, UNDEF, 0, 4))?, 0);
                    assert_eq!(c.run_native(|p| copy(p.cast(), same, src, 0, 0, 3))?, 0);
                }
                Ok(())
            })
            .unwrap();
            drop(text);
            m.collect(true);
            let Some(NativeCell::Array(a)) = m.vm.native_cell(dst) else {
                panic!("Missing destination")
            };
            let tail =
                m.vm.native_cells
                    .root(a.elements().last().unwrap())
                    .unwrap();
            assert_eq!(m.text(&tail).unwrap(), "kept");
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn typed_transfers_clip_ranges_and_reject_overlapping_conversions() {
        let source = "() { const a = new Uint8Array(8); return [a, new Uint16Array(a.buffer), new Float64Array(4)]; }";
        fixture(source, |m, f| {
            // SAFETY: the fixture creates synchronous typed array views of a private buffer.
            let views = unsafe { m.call(f, &[]) }.unwrap();
            let a = super::super::tests::elements(m, &views);
            let (bytes, words, floats) = (a[0], a[1], a[2]);
            let array = m
                .array(&[Value::number(-1.), Value::number(2.5), Value::UNDEFINED])
                .unwrap();
            // SAFETY: the instance remains pinned until all of these operations have returned.
            unsafe { m.context() };
            callbacks::with_frame(&mut m.vm, |c| {
                // SAFETY: all views are reachable through the rooted result.
                unsafe {
                    assert_eq!(c.run_native(|p| copy(p.cast(), bytes, words, 0, 0, 2))?, 0);
                    assert_eq!(
                        c.run_native(|p| copy(p.cast(), bytes, array.bits, 0, 0, 3))?,
                        2
                    );
                    assert_eq!(
                        c.run_native(|p| copy_down(p.cast(), bytes, bytes, 2, 1, 2))?,
                        2
                    );
                    assert_eq!(
                        c.run_native(|p| fill(p.cast(), bytes, enc_i32(257), 3, 30))?,
                        5
                    );
                    assert_eq!(c.run_native(|p| fill(p.cast(), bytes, UNDEF, 1, 2))?, 0);
                    assert_eq!(c.run_native(|p| copy(p.cast(), floats, bytes, 0, 0, 8))?, 4);
                    assert_eq!(
                        c.run_native(|p| copy(p.cast(), array.bits, floats, 0, 0, 8))?,
                        4
                    );
                    assert_eq!(
                        read(c, array.bits)?.elements().collect::<Vec<_>>(),
                        [255, 255, 2, 1].map(enc_i32)
                    );
                }
                Ok(())
            })
            .unwrap();
        });
    }
}
