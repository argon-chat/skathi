use super::{
    numbers, objects, operations::calls, typed, Array, Calls, Header, NativeCell, OperationResult,
    RuntimeTable, ENTRY_COUNT,
};
use crate::aot::abi::{js, op, ty};
use crate::aot::array::Kind;
use redjs::webapi::util::{dec_f64, enc_bool, enc_f64, enc_i32, NULL, UNDEF};

pub(super) mod access;
mod flatten;
mod iterator;
mod join;
mod reorder;
pub(super) use iterator::{
    create as create_iterator, iterator_result, next, ProtocolIterator, ARRAY_ITERATOR_NEXT,
    ITERATOR_IDENTITY, ITERATOR_PROTOTYPE,
};

struct JsArray;
#[skathi_macros::aot_class(Array)]
impl JsArray {
    #[call]
    #[constructor]
    fn construct(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        constructor(c, args)
    }
    #[static_method]
    fn is_array(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let value = super::proxy::checked_target(c, args.first().copied().unwrap_or(UNDEF))?;
        Ok(enc_bool(matches!(
            c.vm.native_cell(value),
            Some(NativeCell::Array(_))
        )))
    }
    #[static_method]
    fn from(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        from(c, args)
    }
    #[static_method]
    fn from_async(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        super::promises::from_async(c, args)
    }
    #[static_method]
    fn of(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        of(c, args)
    }
    #[dispatch]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        method(c, id, receiver, args)
    }
}

const COUNT_MASK: u32 = (1 << 25) - 1;
const INT32_ARGUMENTS: u32 = 1 << 26;
const CAPACITY_SHIFT: u32 = 27;
const RAW_NUMBERS: u32 = 1 << 8;

fn number(raw: u64, allow_marker: bool) -> u64 {
    if allow_marker {
        match raw {
            0x7ffa_0000_0000_0000 | 0x7ffc_0000_0000_0000 => return UNDEF,
            0x7ffb_0000_0000_0000 => return NULL,
            _ => {}
        }
    }
    let n = f64::from_bits(raw);
    enc_f64(if n.is_nan() { f64::NAN } else { n })
}

pub(super) unsafe fn arguments<'a>(count: u32, values: *const u64) -> Result<&'a [u64], String> {
    if count == 0 {
        return Ok(&[]);
    }
    if count > COUNT_MASK || values.is_null() || !values.is_aligned() {
        return Err("Invalid AOT argument buffer.".into());
    }
    // SAFETY: the trusted stub spills count consecutive words for this call.
    Ok(unsafe { std::slice::from_raw_parts(values, count as usize) })
}

fn literal(request: u32, values: &[u64]) -> Result<Array, String> {
    let capacity = request >> CAPACITY_SHIFT;
    let room = match capacity {
        0 | 31 => {
            if values.is_empty() {
                3
            } else {
                values.len() | 1
            }
        }
        n => n as usize,
    };
    if request & INT32_ARGUMENTS != 0 {
        let boxed = values
            .iter()
            .map(|&word| enc_i32(word as i32))
            .collect::<Vec<_>>();
        return Array::literal(Kind::Int32, &boxed, room);
    }
    // Capacity 31 asks the runtime to select the narrowest numeric representation.
    let kind = if capacity == 31 {
        Kind::Int32
    } else {
        Kind::Boxed
    };
    Array::literal(kind, values, room)
}

fn given(value: u64) -> Result<Array, String> {
    match dec_f64(value) {
        Some(n) if (n as u32) as f64 == n => Array::holes(Kind::Int32, n as usize, n as usize | 1),
        Some(_) => Err("Invalid array length.".into()),
        None => Array::literal(Kind::Boxed, &[value], 1),
    }
}

#[cfg_attr(feature = "gc-profile", track_caller)]
fn make(c: &mut Calls<'_>, array: Array) -> Result<u64, String> {
    c.vm.alloc_image_cell(NativeCell::Array(array))
}

fn read<'a>(c: &'a Calls<'_>, address: u64) -> Result<&'a Array, String> {
    match c.vm.native_cell(address) {
        Some(NativeCell::Array(array)) => Ok(array),
        _ => Err("Expected a native array.".into()),
    }
}

pub(super) fn mutate<T>(
    c: &mut Calls<'_>,
    address: u64,
    edit: impl FnOnce(&mut Array) -> Result<T, String>,
) -> Result<T, String> {
    if super::descriptors::frozen(c, address) {
        return Err("Cannot write to a frozen AOT array.".into());
    }
    let Some(NativeCell::Array(array)) = c.vm.native_cell_mut(address) else {
        return Err("Expected a writable native array.".into());
    };
    let before = array.bytes();
    let result = edit(array);
    let growth = array.bytes().saturating_sub(before);
    c.vm.native_charge(growth);
    result
}

pub(super) fn of(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    make(c, Array::new(args)?)
}

pub(super) fn constructor(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let a = if let [v] = args {
        given(*v)?
    } else {
        Array::literal(Kind::Boxed, args, args.len() | 1)?
    };
    make(c, a)
}

pub(super) fn from(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    c.with_callbacks(|c| from_iterable(c, args))
}

fn from_iterable(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let source = args.first().copied().unwrap_or(UNDEF);
    let callback = args.get(1).copied().unwrap_or(UNDEF);
    let this = args.get(2).copied().unwrap_or(UNDEF);
    if callback != UNDEF && !c.callable(callback) {
        return Err("Array.from requires a callable mapper.".into());
    }
    let iter = ProtocolIterator::open(c, source)?;
    let length = if iter.is_none() {
        access::length(c, source)?
    } else {
        usize::MAX
    };
    let mut values = Vec::new();
    for i in 0..length {
        c.between_callbacks(
            values
                .iter()
                .copied()
                .chain(iter.iter().flat_map(|it| [it.object, it.next])),
        );
        let value = if let Some(iter) = &iter {
            let Some(value) = iter.step(c)? else {
                break;
            };
            value
        } else {
            access::element(c, source, i, false)?
        };
        let mapped = if i >= 1_000_000 {
            Err("Array.from exceeds the mini array budget.".into())
        } else if callback == UNDEF {
            Ok(value)
        } else {
            c.host_call(callback, this, &[value, enc_i32(i as i32)])
        };
        values.push(mapped.inspect_err(|_| {
            if let Some(iter) = &iter {
                iter.close_after_error(c);
            }
        })?);
    }
    make(c, Array::new(&values)?)
}

pub(super) fn method(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
    args: &[u64],
) -> Result<u64, String> {
    let arg = |i| args.get(i).copied().unwrap_or(UNDEF);
    if id == js::ARRAY_PROTO_JOIN {
        return join::join(c, receiver, arg(0));
    }
    if id == js::ARRAY_PROTO_TO_STRING {
        return join::to_string(c, receiver);
    }
    match id {
        js::ARRAY_PROTO_AT => access::at(c, receiver, arg(0)),
        js::ARRAY_PROTO_CONCAT => concat(c, receiver, args),
        js::ARRAY_PROTO_COPY_WITHIN
        | js::ARRAY_PROTO_SORT
        | js::ARRAY_PROTO_TO_SORTED
        | js::ARRAY_PROTO_TO_SPLICED
        | js::ARRAY_PROTO_WITH => reorder::method(c, id, receiver, args),
        js::ARRAY_PROTO_TO_LOCALE_STRING => join::locale(c, receiver, args),
        js::ARRAY_PROTO_ENTRIES => iterator::create(c, receiver, iterator::ENTRIES),
        js::ARRAY_PROTO_FLAT | js::ARRAY_PROTO_FLAT_MAP => {
            flatten::flatten(c, receiver, args, id == js::ARRAY_PROTO_FLAT_MAP)
        }
        js::ARRAY_PROTO_KEYS => iterator::create(c, receiver, iterator::KEYS),
        js::ARRAY_PROTO_VALUES | js::ARRAY_PROTO_SYMBOL_ITERATOR => {
            iterator::create(c, receiver, iterator::VALUES)
        }
        js::ARRAY_PROTO_EVERY
        | js::ARRAY_PROTO_FILTER
        | js::ARRAY_PROTO_FIND
        | js::ARRAY_PROTO_FIND_INDEX
        | js::ARRAY_PROTO_FIND_LAST
        | js::ARRAY_PROTO_FIND_LAST_INDEX
        | js::ARRAY_PROTO_FOR_EACH
        | js::ARRAY_PROTO_MAP
        | js::ARRAY_PROTO_REDUCE
        | js::ARRAY_PROTO_REDUCE_RIGHT
        | js::ARRAY_PROTO_SOME => iterate(c, id, receiver, args, None),
        js::ARRAY_PROTO_FILL => {
            let receiver = super::boxed::object(c, receiver)?;
            let len = access::length(c, receiver)?;
            let start = bound(len as i64, position(c, arg(1))?);
            let end = if arg(2) == UNDEF {
                len
            } else {
                bound(len as i64, position(c, arg(2))?)
            };
            if !read(c, receiver).is_ok_and(Array::allows_bulk_writes) {
                for i in start..end {
                    reorder::store(c, receiver, i, arg(0))?;
                }
                return Ok(receiver);
            }
            mutate(c, receiver, |a| {
                for i in start..end {
                    a.put(i, arg(0))?;
                }
                Ok(receiver)
            })
        }
        js::ARRAY_PROTO_INCLUDES | js::ARRAY_PROTO_INDEX_OF | js::ARRAY_PROTO_LAST_INDEX_OF => {
            search(c, id, receiver, args)
        }
        js::ARRAY_PROTO_POP => take(c, receiver, true),
        js::ARRAY_PROTO_PUSH => append(c, receiver, args),
        js::ARRAY_PROTO_REVERSE => reverse(c, receiver),
        js::ARRAY_PROTO_SHIFT => take(c, receiver, false),
        js::ARRAY_PROTO_SLICE => {
            let len = access::length(c, receiver)? as i64;
            let from = position(c, arg(0))?;
            let to = match args.get(1) {
                None | Some(&UNDEF) => i64::MAX,
                Some(&v) => position(c, v)?,
            };
            slice_range(c, receiver, bound(len, from), bound(len, to))
        }
        js::ARRAY_PROTO_SPLICE => {
            let len = access::length(c, receiver)?;
            let start = position(c, arg(0))?;
            let delete = match args.len() {
                0 => 0,
                1 => i64::MAX,
                _ => position(c, arg(1))?,
            };
            splice(
                c,
                receiver,
                len,
                start,
                delete,
                args.get(2..).unwrap_or_default(),
                false,
            )
        }
        js::ARRAY_PROTO_TO_REVERSED => {
            let len = access::length(c, receiver)?;
            let values = (0..len)
                .rev()
                .map(|i| access::element(c, receiver, i, false))
                .collect::<Result<Vec<_>, _>>()?;
            make(c, Array::new(&values)?)
        }
        js::ARRAY_PROTO_UNSHIFT => prepend(c, receiver, args),
        _ => Err("Unknown AOT array method.".into()),
    }
}

fn search(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
    let len = access::length(c, receiver)? as i64;
    let needle = args.first().copied().unwrap_or(UNDEF);
    let reverse = id == js::ARRAY_PROTO_LAST_INDEX_OF;
    let includes = id == js::ARRAY_PROTO_INCLUDES;
    if len == 0 {
        return Ok(if includes {
            enc_bool(false)
        } else {
            enc_i32(-1)
        });
    }
    let offset = match args.get(1) {
        Some(&v) => position(c, v)?,
        None if reverse => len - 1,
        None => 0,
    };
    let start = if offset < 0 { len + offset } else { offset };
    let (begin, end) = if reverse {
        (0, start.saturating_add(1).clamp(0, len))
    } else {
        (start.clamp(0, len), len)
    };
    let mut found = -1;
    for step in begin..end {
        let i = if reverse { end - 1 - step } else { step } as usize;
        let value = access::element(c, receiver, i, !includes)?;
        if value == 0 {
            continue;
        }
        if c.equal(value, needle, false)
            || (includes
                && dec_f64(needle).is_some_and(f64::is_nan)
                && dec_f64(value).is_some_and(f64::is_nan))
        {
            found = i as i32;
            break;
        }
    }
    Ok(if includes {
        enc_bool(found >= 0)
    } else {
        enc_i32(found)
    })
}

pub(super) fn iterate(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
    args: &[u64],
    typed_kind: Option<u32>,
) -> Result<u64, String> {
    c.with_callbacks(|c| iterate_elements(c, id, receiver, args, typed_kind))
}

fn iterate_elements(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
    args: &[u64],
    typed_kind: Option<u32>,
) -> Result<u64, String> {
    let len = access::length(c, receiver)?;
    let callback = args
        .first()
        .copied()
        .filter(|&v| c.callable(v))
        .ok_or("Array method requires a callable argument.")?;
    let closure = matches!(c.vm.native_cell(callback), Some(NativeCell::Closure(_)));
    let reduce = matches!(id, js::ARRAY_PROTO_REDUCE | js::ARRAY_PROTO_REDUCE_RIGHT);
    let reverse = matches!(
        id,
        js::ARRAY_PROTO_FIND_LAST | js::ARRAY_PROTO_FIND_LAST_INDEX | js::ARRAY_PROTO_REDUCE_RIGHT
    );
    let mut accumulator = args.get(1).copied();
    let this = if reduce {
        UNDEF
    } else {
        accumulator.unwrap_or(UNDEF)
    };
    let custom =
        if typed_kind.is_none() && matches!(id, js::ARRAY_PROTO_FILTER | js::ARRAY_PROTO_MAP) {
            access::species(c, receiver, if id == js::ARRAY_PROTO_MAP { len } else { 0 })?
        } else {
            None
        };
    let mut kept = 0;
    let mapped = if id == js::ARRAY_PROTO_MAP
        && let Some(kind) = typed_kind
    {
        Some(typed::species_output(c, receiver, kind, len)?)
    } else {
        None
    };
    let mut output = if id == js::ARRAY_PROTO_MAP && mapped.is_none() && custom.is_none() {
        vec![0; len]
    } else {
        vec![]
    };
    // Callbacks can replace the butterfly or shorten the array. Only length is snapshotted.
    for step in 0..len {
        c.between_callbacks(
            output
                .iter()
                .copied()
                .chain(custom)
                .chain(accumulator)
                .chain(mapped.map(|(bits, _)| bits)),
        );
        let i = if reverse { len - 1 - step } else { step };
        let value = access::element(
            c,
            receiver,
            i,
            typed_kind.is_none()
                && !matches!(
                    id,
                    js::ARRAY_PROTO_FIND
                        | js::ARRAY_PROTO_FIND_INDEX
                        | js::ARRAY_PROTO_FIND_LAST
                        | js::ARRAY_PROTO_FIND_LAST_INDEX
                ),
        )?;
        if value == 0 {
            continue;
        }
        let index = enc_i32(i as i32);
        if reduce && accumulator.is_none() {
            accumulator = Some(value);
            continue;
        }
        let argv = [accumulator.unwrap_or(UNDEF), value, index, receiver];
        let inputs = if reduce { &argv[..] } else { &argv[1..] };
        let result = if closure {
            c.invoke_callback(callback, this, inputs)?
        } else {
            c.host_call(callback, this, inputs)?
        };
        match id {
            js::ARRAY_PROTO_EVERY if !c.truthy(result) => return Ok(enc_bool(false)),
            js::ARRAY_PROTO_FILTER if c.truthy(result) => {
                if let Some(target) = custom {
                    access::define(c, target, kept, value)?;
                    kept += 1;
                } else {
                    output.push(value);
                }
            }
            js::ARRAY_PROTO_FIND | js::ARRAY_PROTO_FIND_LAST if c.truthy(result) => {
                return Ok(value);
            }
            js::ARRAY_PROTO_FIND_INDEX | js::ARRAY_PROTO_FIND_LAST_INDEX if c.truthy(result) => {
                return Ok(index);
            }
            js::ARRAY_PROTO_MAP => {
                if let Some((_, handle)) = mapped {
                    typed::write(c, handle, i, result)?;
                } else if let Some(target) = custom {
                    access::define(c, target, i, result)?;
                } else {
                    output[i] = result;
                }
            }
            js::ARRAY_PROTO_REDUCE | js::ARRAY_PROTO_REDUCE_RIGHT => accumulator = Some(result),
            js::ARRAY_PROTO_SOME if c.truthy(result) => return Ok(enc_bool(true)),
            _ => {}
        }
    }
    if let Some(target) = custom {
        return Ok(target);
    }
    match id {
        js::ARRAY_PROTO_EVERY | js::ARRAY_PROTO_SOME => Ok(enc_bool(id == js::ARRAY_PROTO_EVERY)),
        js::ARRAY_PROTO_FILTER | js::ARRAY_PROTO_MAP => match (mapped, typed_kind) {
            (Some((bits, _)), _) => Ok(bits),
            (_, Some(kind)) => {
                let (bits, handle) = typed::species_output(c, receiver, kind, output.len())?;
                for (i, &v) in output.iter().enumerate() {
                    typed::write(c, handle, i, v)?;
                }
                Ok(bits)
            }
            _ => make(c, Array::new(&output)?),
        },
        js::ARRAY_PROTO_FIND_INDEX | js::ARRAY_PROTO_FIND_LAST_INDEX => Ok(enc_i32(-1)),
        js::ARRAY_PROTO_REDUCE | js::ARRAY_PROTO_REDUCE_RIGHT => accumulator
            .ok_or_else(|| "Cannot reduce an empty array without an initial value.".into()),
        _ => Ok(UNDEF),
    }
}

fn replace(
    c: &mut Calls<'_>,
    base: u64,
    len: usize,
    at: usize,
    count: usize,
    values: &[u64],
) -> Result<u64, String> {
    let new_len = len - count + values.len();
    if let Some(NativeCell::Array(a)) = c.vm.native_cell(base) {
        if a.len() == len && a.allows_bulk_writes() {
            return mutate(c, base, |a| {
                a.replace(at, count, values)?;
                Ok(enc_i32(a.len() as i32))
            });
        }
    } else if new_len > 1_000_000 {
        return Err("Array-like receiver exceeds the mini array budget.".into());
    }
    if values.len() < count {
        for i in at + count..len {
            let item = access::element(c, base, i, true)?;
            reorder::store(c, base, i - count + values.len(), item)?;
        }
        for i in (new_len..len).rev() {
            reorder::store(c, base, i, 0)?;
        }
    } else if values.len() > count {
        for i in (at + count..len).rev() {
            let item = access::element(c, base, i, true)?;
            reorder::store(c, base, i - count + values.len(), item)?;
        }
    }
    for (i, &item) in values.iter().enumerate() {
        reorder::store(c, base, at + i, item)?;
    }
    let key = c.layout.intern(&c.image, "length")?;
    let result = enc_i32(new_len as i32);
    objects::put(c, base, key, result)?;
    Ok(result)
}

fn append(c: &mut Calls<'_>, address: u64, values: &[u64]) -> Result<u64, String> {
    let len = access::length(c, address)?;
    replace(c, address, len, len, 0, values)
}

fn prepend(c: &mut Calls<'_>, address: u64, values: &[u64]) -> Result<u64, String> {
    let len = access::length(c, address)?;
    replace(c, address, len, 0, 0, values)
}

fn take(c: &mut Calls<'_>, address: u64, last: bool) -> Result<u64, String> {
    let len = access::length(c, address)?;
    let index = if last { len.saturating_sub(1) } else { 0 };
    let value = if len == 0 {
        UNDEF
    } else {
        access::element(c, address, index, false)?
    };
    replace(c, address, len, index, usize::from(len != 0), &[])?;
    Ok(value)
}

fn reverse(c: &mut Calls<'_>, base: u64) -> Result<u64, String> {
    let base = super::boxed::object(c, base)?;
    if read(c, base).is_ok_and(Array::allows_bulk_writes) {
        mutate(c, base, Array::reverse)?;
    } else {
        let len = access::length(c, base)?;
        for low in 0..len / 2 {
            let high = len - low - 1;
            let a = access::element(c, base, low, true)?;
            let b = access::element(c, base, high, true)?;
            if a != 0 || b != 0 {
                reorder::store(c, base, low, b)?;
                reorder::store(c, base, high, a)?;
            }
        }
    }
    Ok(base)
}

fn position(c: &mut Calls<'_>, bits: u64) -> Result<i64, String> {
    Ok(numbers::coerce(c, bits)? as i64)
}

pub(super) fn bound(len: i64, v: i64) -> usize {
    (if v < 0 { (len + v).max(0) } else { v.min(len) }) as usize
}

fn concat(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
    if matches!(receiver, NULL | UNDEF) {
        return Err("Array.concat requires a non-null receiver.".into());
    }
    let custom = access::species(c, receiver, 0)?;
    let mut result = Array::new(&[])?;
    let mut len = 0;
    for &source in std::iter::once(&receiver).chain(args) {
        let spread = access::spreadable(c, source)?;
        let count = if spread {
            access::length(c, source)?
        } else {
            1
        };
        if custom.is_none() {
            result.set_len(len + count)?;
        }
        for i in 0..count {
            let value = if spread {
                access::element(c, source, i, true)?
            } else {
                source
            };
            if value != 0 {
                if let Some(target) = custom {
                    access::define(c, target, len + i, value)?;
                } else {
                    result.put(len + i, value)?;
                }
            }
        }
        len += count;
    }
    if let Some(target) = custom {
        return access::finish(c, target, len);
    }
    make(c, result)
}

fn slice(c: &mut Calls<'_>, address: u64, from: i64, to: i64) -> Result<u64, String> {
    let len = access::length(c, address)? as i64;
    slice_range(c, address, bound(len, from), bound(len, to))
}

fn slice_range(c: &mut Calls<'_>, address: u64, start: usize, end: usize) -> Result<u64, String> {
    let count = end.saturating_sub(start);
    if let Some(target) = access::species(c, address, count)? {
        for i in 0..count {
            let value = access::element(c, address, start + i, true)?;
            if value != 0 {
                access::define(c, target, i, value)?;
            }
        }
        return access::finish(c, target, count);
    }
    let kind = match c.vm.native_cell(address) {
        Some(NativeCell::Array(a)) => a.kind(),
        _ => Kind::Boxed,
    };
    let values = (start..end)
        .map(|i| access::element(c, address, i, true))
        .collect::<Result<Vec<_>, _>>()?;
    make(c, Array::literal(kind, &values, values.len() | 1)?)
}

fn splice(
    c: &mut Calls<'_>,
    addr: u64,
    len: usize,
    start: i64,
    delete: i64,
    items: &[u64],
    discard: bool,
) -> Result<u64, String> {
    let at = bound(len as i64, start);
    let count = (delete.max(0) as usize).min(len - at);
    let result = slice_range(c, addr, at, at + count)?;
    replace(c, addr, len, at, count, items)?;
    Ok(if discard { 1 } else { result })
}

fn splice_values(
    c: &mut Calls<'_>,
    addr: u64,
    start: u64,
    del: u64,
    items: &[u64],
) -> Result<u64, String> {
    let len = access::length(c, addr)?;
    let start = position(c, start)?;
    let del = position(c, del)?;
    splice(c, addr, len, start, del, items, false)
}

fn spread(a: &Array) -> Vec<u64> {
    a.elements()
        .map(|v| if v == 0 { UNDEF } else { v })
        .collect()
}

pub(super) fn consume(
    c: &mut Calls<'_>,
    source: u64,
    mut visit: impl FnMut(&mut Calls<'_>, u64) -> Result<(), String>,
) -> Result<(), String> {
    let iter = ProtocolIterator::open(c, source)?.ok_or("Expected an iterable source.")?;
    while let Some(value) = iter.step(c)? {
        visit(c, value).inspect_err(|_| iter.close_after_error(c))?;
    }
    Ok(())
}

pub(super) fn iterable(c: &mut Calls<'_>, source: u64) -> Result<Vec<u64>, String> {
    take_iterable(c, source, usize::MAX)
}

fn take_iterable(c: &mut Calls<'_>, source: u64, limit: usize) -> Result<Vec<u64>, String> {
    ProtocolIterator::open(c, source)?
        .ok_or("Expected an iterable value.")?
        .collect(c, limit)
}

fn run(c: &mut Calls<'_>, f: impl FnOnce(&mut Calls<'_>) -> Result<u64, String>) -> u64 {
    f(c).unwrap_or_else(|e| c.fail(e))
}

// Throwing operations return the exception in the second word for a value, the first for void.
macro_rules! op {
    (value $name:ident($c:ident $(, $arg:ident: $ty:ty)*) $body:block) => {
        #[skathi_macros::aot_fn]
        unsafe fn $name(instance: *const *const RuntimeTable, $($arg: $ty),*) -> OperationResult {
            // SAFETY: the executing image owns this callback context until the stub returns.
            let value = run(unsafe { calls(instance) }, |$c| $body);
            OperationResult { value, exception: 0 }
        }
    };
    (word $name:ident($c:ident $(, $arg:ident: $ty:ty)*) $body:block) => {
        #[skathi_macros::aot_fn]
        unsafe fn $name(instance: *const *const RuntimeTable, $($arg: $ty),*) -> u64 {
            // SAFETY: the executing image owns this callback context until the stub returns.
            run(unsafe { calls(instance) }, |$c| $body)
        }
    };
}

mod bulk;
mod operations;
pub(super) use operations::{default_array_iterator, default_literal_iterator};
mod prefetch;

op!(value new_array(c, request: u32, ptr: *const u64) {
    // SAFETY: the low 25 bits count words, the high bits select storage and capacity.
    let values = unsafe { arguments(request & COUNT_MASK, ptr)? };
    make(c, literal(request, values)?)
});

op!(value new_indexed(c, count: u32, ptr: *const u64, mode: u32) {
    // SAFETY: the argument buffer contains count raw numbers or boxed values.
    let values = unsafe { arguments(count, ptr)? };
    let kind = Kind::decode(mode & !RAW_NUMBERS)?;
    let boxed;
    let values = if mode & RAW_NUMBERS != 0 {
        boxed = values.iter().map(|&v| number(v, true)).collect::<Vec<_>>();
        &boxed[..]
    } else {
        values
    };
    make(c, Array::literal(kind, values, values.len() | 1)?)
});

op!(value new_doubles(c, mask: u32, a: f64, b: f64, d: f64, e: f64) {
    let values = [a, b, d, e];
    let n = (mask & 255) as usize;
    let values = values.get(..n).ok_or("Invalid AOT numeric array literal.")?;
    let mut boxed = [0; 4];
    for (i, n) in values.iter().enumerate() {
        boxed[i] = number(n.to_bits(), mask & (1 << (8 + i)) == 0);
    }
    make(c, Array::literal(Kind::Double, &boxed[..n], n | 1)?)
});

op!(value new_given(c, value: u64) { make(c, given(value)?) });
op!(word new_array_iterator(c, source:u64, kind:u32) {
    iterator::create(c, source, kind)
});
op!(value packed_holes(c, sizes: u32, mode: u32) {
    make(c, Array::holes(Kind::decode(mode)?, (sizes & 255) as usize, (sizes >> 8) as usize)?)
});
op!(value holes(c, _source: u64, len: usize, mode: u32, _flags: u32) {
    make(c, Array::holes(Kind::decode(mode)?, len, len | 1)?)
});
op!(value empty_at_site(c, _profile: usize, mode: u32) {
    make(c, Array::holes(Kind::decode(mode)?, 0, 3)?)
});
op!(word sized_at_site(c, _profile: usize, request: u32) {
    let kind = Kind::decode(request >> 16)?;
    make(c, Array::holes(kind, (request & 255) as usize, ((request >> 8) & 255) as usize)?)
});
op!(value holes_at_site(c, _profile: usize, _source: u64, len: usize, mode: u32) {
    let kind = if mode == 3 { Kind::Int32 } else { Kind::decode(mode)? };
    make(c, Array::holes(kind, len, len | 1)?)
});
op!(word new_list(c, src: u64, request: u32) {
    let a = read(c, src)?;
    let capacity = (request >> 1) as usize;
    if capacity < a.len() || capacity > 127 {
        return Ok(0);
    }
    let kind = if request & 1 == 0 { Kind::Int32 } else { Kind::Boxed };
    let copy = Array::literal(kind, &spread(a), capacity)?;
    make(c, copy)
});
op!(value array_copy(c, addr: u64) { slice(c, addr, 0, i64::MAX) });
op!(value array_concat(c, addr: u64, item: u64) { concat(c, addr, &[item]) });
op!(value array_join(c, addr: u64, sep: u64) {
    join::join(c, addr, if sep == 0 { UNDEF } else { sep })
});
op!(value generic_join(c, addr: u64, sep: u64, _function: u64) { join::join(c, addr, sep) });
op!(value array_to_string(c, addr: u64, _function: u64) { join::to_string(c, addr) });
op!(value array_slice(c, addr: u64, from: i64, to: i64) { slice(c, addr, from, to) });
op!(value push(c, addr: u64, x: u64) { append(c, addr, &[x]) });
op!(value push_two(c, addr: u64, x: u64, y: u64) { append(c, addr, &[x, y]) });
op!(value push_three(c, addr: u64, x: u64, y: u64, z: u64) { append(c, addr, &[x, y, z]) });
op!(value push_four(c, addr: u64, x: u64, y: u64, z: u64, w: u64) { append(c, addr, &[x, y, z, w]) });
op!(value unshift(c, addr: u64, x: u64) { prepend(c, addr, &[x]) });
op!(value unshift_two(c, addr: u64, x: u64, y: u64) { prepend(c, addr, &[x, y]) });
op!(value unshift_three(c, addr: u64, x: u64, y: u64, z: u64) { prepend(c, addr, &[x, y, z]) });
op!(value unshift_four(c, addr: u64, x: u64, y: u64, z: u64, w: u64) { prepend(c, addr, &[x, y, z, w]) });
op!(value shift(c, addr: u64) { take(c, addr, false) });
op!(value pop(c, addr: u64) { take(c, addr, true) });
op!(value at(c, addr: u64, pos: u64) {
    access::at(c, addr, pos)
});
op!(value splice_items(c, addr: u64, start: i32, del: i32, count: u32, ptr: *const u64) {
    // SAFETY: count bounds the boxed insertions in the calling frame.
    let items = unsafe { arguments(count, ptr)? };
    let len = access::length(c, addr)?;
    splice(c, addr, len, i64::from(start), i64::from(del), items, false)
});
op!(value splice_discard(c, addr: u64, start: i32, del: i32, count: u32, ptr: *const u64) {
    // SAFETY: count bounds the boxed insertions in the calling frame.
    let items = unsafe { arguments(count, ptr)? };
    let len = access::length(c, addr)?;
    splice(c, addr, len, i64::from(start), i64::from(del), items, true)
});
op!(value splice_empty(c, addr: u64, start: u64, del: u64) {
    splice_values(c, addr, start, del, &[])
});
op!(value splice_one(c, addr: u64, start: u64, del: u64, x: u64) {
    splice_values(c, addr, start, del, &[x])
});
op!(value splice_two(c, addr: u64, start: u64, del: u64, x: u64, y: u64) {
    splice_values(c, addr, start, del, &[x, y])
});
op!(word append_elements(c, addr: u64, src: u64) {
    let values = spread(read(c, src)?);
    append(c, addr, &values)?;
    Ok(0)
});
op!(word destructure(c, src:u64, len:u32, dst:*mut u64) {
    if len > COUNT_MASK || (len != 0 && (dst.is_null() || !dst.is_aligned())) {
        return Err("Invalid AOT destructuring buffer.".into());
    }
    let items = take_iterable(c, src, len as usize)?;
    for i in 0..len as usize {
        // SAFETY: the image stub reserves len output slots in the active frame.
        unsafe { dst.add(i).write(items.get(i).copied().unwrap_or(UNDEF)); }
    }
    Ok(0)
});
op!(word append_iterable(c, addr: u64, src: u64) {
    let values = iterable(c, src)?;
    append(c, addr, &values)?;
    Ok(0)
});
op!(value list_of_iterable(c, src: u64) {
    let values = iterable(c, src)?;
    make(c, Array::new(&values)?)
});
op!(word append_members(c, addr: u64, src: u64) {
    let values = super::collections::entries(c, src)?.1.map(|(key, _)| key).collect::<Vec<_>>();
    append(c, addr, &values)?;
    Ok(0)
});
op!(word append_map_values(c, addr: u64, src: u64) {
    let (map, entries) = super::collections::entries(c, src)?;
    if !map {
        return Err("Expected an AOT Map.".into());
    }
    let values = entries.map(|(_, value)| value).collect::<Vec<_>>();
    append(c, addr, &values)?;
    Ok(0)
});
op!(value append_hole(c, addr: u64) {
    mutate(c, addr, |a| { a.set_len(a.len() + 1)?; Ok(addr) })
});
op!(word set_len(c, addr: u64, len: u32) {
    mutate(c, addr, |a| { a.set_len(len as usize)?; Ok(0) })
});
op!(value truncate(c, addr: u64, len: u32) {
    mutate(c, addr, |a| { a.set_len(len as usize)?; Ok(addr) })
});
pub(super) fn put_index(
    c: &mut Calls<'_>,
    addr: u64,
    v: u64,
    index: usize,
    strict: bool,
) -> Result<u64, String> {
    // A GC write guard must not intern a permanent property name per array index.
    if let Some(NativeCell::Array(a)) = c.vm.native_cell(addr)
        && a.allows_bulk_writes()
        && let Some(slot) = a.element(index)
        && (slot != 0 || access::plain_hole(c, addr, index))
    {
        c.vm.array_store(addr, index, v)?;
        return Ok(0);
    }
    let key = c.layout.intern(&c.image, &index.to_string())?;
    objects::assign(c, addr, key, v, strict)?;
    Ok(0)
}
op!(word put(c, addr: u64, v: u64, index: usize) {
    put_index(c,addr,v,index,true)
});
op!(word put_sloppy(c, addr: u64, v: u64, index: usize) {
    put_index(c,addr,v,index,false)
});
op!(word put_number(c, addr: u64, v: u64, index: usize) {
    if dec_f64(v).is_some_and(|x| !x.is_nan()) {
        mutate(c, addr, |a| { a.widen_to_double(); Ok(()) })?;
    }
    put_index(c,addr,v,index,true)
});
op!(word put_at_number(c, addr: u64, v: u64, index: f64) {
    super::keyed::write(c,addr,enc_f64(index),v,true)?;
    Ok(0)
});
op!(word reserve(c, addr: u64, room: usize) {
    mutate(c, addr, |a| { a.reserve(room)?; Ok(0) })
});
op!(word to_doubles(c, addr: u64) {
    mutate(c, addr, |a| { a.widen_to_double(); Ok(0) })
});
pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    bulk::install(slots);
    slots[op::PREFETCH_ELEMENTS] = prefetch::prefetch as *const ();
    operations::install(slots);
    slots[op::NEW_ARRAY_OF_GIVEN] = new_given as *const ();
    slots[op::NEW_FROM_DATA] = super::data::new_from_data as *const ();
    slots[op::NEW_ARRAY] = new_array as *const ();
    slots[op::NEW_ARRAY_OF_LIST] = new_list as *const ();
    slots[op::NEW_ARRAY_OF_HOLES] = packed_holes as *const ();
    slots[op::NEW_ARRAY_AT_REVIEWED_SITE] = empty_at_site as *const ();
    slots[op::NEW_ARRAY_WITH_LENGTH_AT_REVIEWED_SITE] = sized_at_site as *const ();
    slots[op::ARRAY_PUSH] = push as *const ();
    slots[op::ARRAY_SLICE] = array_slice as *const ();
    slots[op::ARRAY_COPY] = array_copy as *const ();
    slots[op::APPEND_ELEMENTS] = append_elements as *const ();
    slots[op::SET_ARRAY_LENGTH] = set_len as *const ();
    slots[op::SET_ARRAY_LENGTH_IN_SLOPPY_CODE] = set_len as *const ();
    slots[op::APPEND_MEMBERS] = append_members as *const ();
    slots[op::APPEND_VALUES_OF_MAP] = append_map_values as *const ();
    slots[op::APPEND_HOLE] = append_hole as *const ();
    slots[op::RESERVE_ARRAY_CAPACITY] = reserve as *const ();
    slots[op::GROW_FILLED_ARRAY] = reserve as *const ();
    slots[op::CONVERT_TO_DOUBLE_STORAGE] = to_doubles as *const ();
    slots[op::ARRAY_PUT_AT_INDEX] = put as *const ();
    slots[op::ARRAY_PUT_AT_INDEX_IN_SLOPPY_CODE] = put_sloppy as *const ();
    slots[op::ARRAY_PUT_NUMBER_AT_INDEX] = put_number as *const ();
    slots[op::ARRAY_PUT_AT_NUMBER] = put_at_number as *const ();
    slots[op::DESTRUCTURE_ITERABLE] = destructure as *const ();
    slots[op::APPEND_ITERABLE] = append_iterable as *const ();
    slots[op::LIST_OF_ITERABLE] = list_of_iterable as *const ();
    slots[op::ARRAY_SPLICE] = splice_items as *const ();
    slots[op::ARRAY_SPLICE_DISCARDING] = splice_discard as *const ();
    slots[op::ARRAY_UNSHIFT] = unshift as *const ();
    slots[op::ARRAY_PUSH_TWO] = push_two as *const ();
    slots[op::ARRAY_PUSH_THREE] = push_three as *const ();
    slots[op::ARRAY_PUSH_FOUR] = push_four as *const ();
    slots[op::ARRAY_JOIN] = array_join as *const ();
    slots[op::ARRAY_JOIN_OF_ANY_RECEIVER] = generic_join as *const ();
    slots[op::ARRAY_TO_STRING_OF_ANY_RECEIVER] = array_to_string as *const ();
    slots[op::ARRAY_AT_GENERIC] = at as *const ();
    slots[op::ARRAY_CONCAT_GENERIC] = array_concat as *const ();
    slots[op::ARRAY_POP_GENERIC] = pop as *const ();
    slots[op::ARRAY_SHIFT_GENERIC] = shift as *const ();
    slots[op::ARRAY_UNSHIFT_GENERIC] = unshift as *const ();
    slots[op::ARRAY_UNSHIFT_TWO] = unshift_two as *const ();
    slots[op::ARRAY_UNSHIFT_THREE] = unshift_three as *const ();
    slots[op::ARRAY_UNSHIFT_FOUR] = unshift_four as *const ();
    slots[op::ARRAY_SPLICE_GENERIC] = splice_empty as *const ();
    slots[op::ARRAY_SPLICE_ITEM_GENERIC] = splice_one as *const ();
    slots[op::ARRAY_SPLICE_TWO_ITEMS_GENERIC] = splice_two as *const ();
    slots[op::ARRAY_OF_LENGTH_OR_ELEMENT] = new_given as *const ();
    slots[op::NEW_ARRAY_WITH_INDEXING_TYPE] = new_indexed as *const ();
    slots[op::NEW_ARRAY_FROM_DOUBLES] = new_doubles as *const ();
    slots[op::NEW_ARRAY_ITERATOR] = new_array_iterator as *const ();
    slots[op::TRUNCATE_NEW_ARRAY] = truncate as *const ();
    slots[op::NEW_ARRAY_WITH_HOLES] = holes as *const ();
    slots[op::NEW_ARRAY_WITH_HOLES_AT_SITE] = holes_at_site as *const ();
    slots[op::STRAIGHT_STEP_ARRAY_ITERATOR] = iterator::straight_step as *const ();
}

#[cfg(test)]
mod tests {
    use super::super::{tests::fixture, Instance, Value};
    use super::*;

    pub(super) fn elements(m: &Instance<'_>, value: &Value) -> Vec<u64> {
        let Some(NativeCell::Array(a)) = m.vm.native_cell(value.bits) else {
            panic!("Expected an array result");
        };
        a.elements().collect()
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn restricted_native_arrays_can_shrink_above_the_array_like_budget() {
        fixture(
            r#"() {
                const size = 1_000_002;
                const tail = new Array(size);
                tail[size - 1] = 9;
                Object.preventExtensions(tail);
                const last = Array.prototype.pop.call(tail);
                const head = new Array(size);
                head[0] = 7;
                Object.defineProperty(head, 1, {get(){ return 8; }, configurable: true});
                head[size - 1] = 11;
                const first = Array.prototype.shift.call(head);
                return [last, tail.length, first, head.length, head[0], 1 in head, head[size - 2]].join("|");
            }"#,
            |m, f| {
                // SAFETY: both arrays and the getter belong to the synchronous entry.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "9|1000001|7|1000001|8|false|11");
                assert!(m.layout.lookup(&m.image, "500123").is_none());
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn restricted_shift_respects_inherited_accessors_and_readonly_elements() {
        fixture(
            r#"() {
                const a = new Array(4);
                let seen = 0;
                const proto = Object.create(Array.prototype);
                Object.defineProperty(proto, "1", {
                    get() { return 11; },
                    set(value) { seen = value; }
                });
                Object.setPrototypeOf(a, proto);
                a[0] = 7;
                a[2] = 18;
                Object.preventExtensions(a);
                const first = Array.prototype.shift.call(a);
                const b = [3, 4];
                Object.defineProperty(b, 0, {writable: false});
                let blocked = false;
                try { Array.prototype.shift.call(b); } catch (e) { blocked = e instanceof TypeError; }
                return [first, a[0], seen, 2 in a, a.length, blocked, b.join()].join("|");
            }"#,
            |m, f| {
                // SAFETY: the arrays and prototype belong to this synchronous entry.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "7|11|18|false|3|true|3,4");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn borrowed_push_keeps_the_array_like_budget() {
        fixture(
            "() { return Array.prototype.push.call({ length: 1_000_000 }, 1); }",
            |m, f| {
                // SAFETY: the target is local to this entry.
                let error = unsafe { m.call(f, &[]) }.unwrap_err();
                assert!(error.contains("array budget"), "{error}");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn sealed_array_length_preserves_index_getters() {
        fixture(
            r#"() {
                const a = [1];
                Object.defineProperty(a, "0", {get() { return 7; }, configurable: true});
                Object.seal(a);
                return !Reflect.set(a, "length", 0) && a.length === 1 && a[0] === 7;
            }"#,
            |m, f| {
                // SAFETY: the sealed array and its getter belong to the image.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(result.as_bool(), Some(true));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn splice_reads_and_deletes_index_getters() {
        fixture(
            r#"() {
                const a = [1, 2];
                Object.defineProperty(a, "1", {get() { return 9; }, configurable: true});
                a.splice(0, 1);
                const moved = a[0];
                a.push(5);
                return moved === 9 && a[1] === 5;
            }"#,
            |m, f| {
                // SAFETY: all mutations target the entry's own array.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(result.as_bool(), Some(true));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn borrowed_mutators_move_array_like_properties_and_holes() {
        fixture(
            r#"() {
                const p = Array.prototype;
                const o = {length: 0};
                const size = p.push.call(o, 7, 8, 9);
                const pop = p.pop.call(o);
                const front = p.unshift.call(o, 1, 2);
                const shift = p.shift.call(o);
                delete o[1];
                p.reverse.call(o);
                const gap = !(1 in o);
                const gone = p.splice.call(o, 1, 1, 4, 5);
                p.fill.call(o, 6, 2, -1);
                return [size,pop,front,shift,gap,gone.length,0 in gone,o.length,o[0],o[1],o[2],o[3]].join("|");
            }"#,
            |m, f| {
                // SAFETY: all mutations target the entry's own plain object.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "3|9|4|1|true|1|false|4|8|4|6|2");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn array_from_observes_iterators_and_closes_on_mapper_failure() {
        fixture(
            r#"(from: string) {
                let closed = 0;
                const source = [1,2];
                source[Symbol.iterator] = () => [7].values();
                const it = source.values();
                it.next = () => ({done:true,value:undefined});
                const other = {
                    [Symbol.iterator]() { return this; },
                    next(){ return {value:1, done:false}; },
                    return(){ closed++; throw 2; }
                };
                let reason: unknown;
                try { Array[from](other, () => { throw 9; }); } catch(e) { reason = e; }
                return [Array[from](source)[0],Array[from](it).length,Array[from]({}).length,
                    Array[from]({length:"2"}).length,closed,reason];
            }"#,
            |m, f| {
                let key = m.string("from").unwrap();
                // SAFETY: the source and mapper execute within the active probe frame.
                let result = unsafe { m.call(f, &[key]) }.unwrap();
                assert_eq!(elements(m, &result), [7, 0, 0, 2, 1, 9].map(enc_i32));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn array_methods_observe_positions_prototypes_and_primitive_conversion() {
        fixture(
            r#"(slice:string, map:string) {
                let reads = 0;
                const a = [,8,,];
                Object.setPrototypeOf(a,Object.create(Array.prototype,{0:{value:7}}));
                Object.defineProperty(a,"constructor",{get(){reads++;return Array;}});
                const b = a[slice]("0","3");
                const c = a[map](x => x);
                const depth = {valueOf(){return 1;}} as unknown as number;
                const inner = [1];
                inner.toString = () => "x";
                const item = {toString(){return {};}, valueOf(){return 5;}};
                const sep = {[Symbol.toPrimitive](hint:string){return hint;}} as unknown as string;
                const cycle: unknown[] = [];
                cycle.push(cycle);
                return [reads,b[0],2 in b,c.at("1"),c.indexOf(7,"1"),
                        [[4]].flat(depth)[0],[inner,item].join(sep),cycle.join()].join("|");
            }"#,
            |m, f| {
                let args = [m.string("slice").unwrap(), m.string("map").unwrap()];
                // SAFETY: all prototype overrides belong to local arrays in this image.
                let result = unsafe { m.call(f, &args) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "2|7|false|8|-1|4|xstring5|");
            },
        );
    }

    #[test]
    fn literal_flags_select_int32_and_double_storage() {
        let a = literal(
            2 | INT32_ARGUMENTS | (3 << CAPACITY_SHIFT),
            &[0xffff_ffff, 1],
        )
        .unwrap();
        assert_eq!(a.kind(), Kind::Int32);
        assert_eq!(a.elements().collect::<Vec<_>>(), [enc_i32(-1), enc_i32(1)]);
        let b = literal(1 | (31 << CAPACITY_SHIFT), &[enc_f64(3.5)]).unwrap();
        assert_eq!(b.kind(), Kind::Double);
        assert_eq!(number(0x7ffb_0000_0000_0000, true), NULL);
        assert_eq!(number(0x7ffb_0000_0000_0000, false), enc_f64(f64::NAN));
        assert!(given(enc_f64(1.5)).is_err());
        assert!(given(enc_i32(-1)).is_err());
        assert_eq!(given(UNDEF).unwrap().values(), &[UNDEF]);
        assert_eq!(given(enc_f64(-0.)).unwrap().len(), 0);
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_destructure_reads_host_and_typed_arrays() {
        fixture(
            "(items: number[]) { const [x,y,z] = items; return [items.length, items[1], x, y, z]; }",
            |m, f| {
                let values = [crate::engine::num(4.), crate::engine::num(8.)];
                let list = m.vm.array(values.to_vec());
                let typed = m.vm.aot_typed_new(2, &[list]).unwrap();
                let inputs = [list, typed].map(|handle| {
                    let bits = m.bindings.wrap(&mut m.vm, handle).unwrap();
                    m.vm.native_cells.root(bits).unwrap()
                });
                for input in inputs {
                    m.collect(true);
                    // SAFETY: the redjs array stays reachable through its AOT wrapper.
                    let result = unsafe { m.call(f, &[input]) }.unwrap();
                    assert_eq!(
                        elements(m, &result),
                        [enc_i32(2), enc_i32(8), enc_i32(4), enc_i32(8), UNDEF]
                    );
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_destructure_consumes_only_requested_elements() {
        fixture(
            "(items:unknown[]) { const it=items.values(); const [x,y]=it; return [x,y,it.next().value]; }",
            |m, f| {
                for (values, expected) in [
                    (vec![1.], [enc_i32(1), UNDEF, UNDEF]),
                    (vec![1., 2., 3.], [enc_i32(1), enc_i32(2), enc_i32(3)]),
                ] {
                    let values = values.into_iter().map(Value::number).collect::<Vec<_>>();
                    let items = m.array(&values).unwrap();
                    // SAFETY: the array and iterator belong to this instance.
                    let result = unsafe { m.call(f, &[items]) }.unwrap();
                    assert_eq!(elements(m, &result), expected);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_append_iterable_handles_holes_and_unicode() {
        fixture(
            "(xs:Iterable<unknown>, v:unknown) { return [v, ...xs, v]; }",
            |m, f| {
                assert!(m.image.uses(op::APPEND_ITERABLE));
                let sparse =
                    m.vm.alloc_native(NativeCell::Array(Array::new(&[0, NULL]).unwrap()))
                        .unwrap();
                // SAFETY: the source is a rooted array with one absent element.
                let result = unsafe { m.call(f, &[sparse, Value::number(4.)]) }.unwrap();
                assert_eq!(elements(m, &result), [enc_i32(4), UNDEF, NULL, enc_i32(4)]);
                let s = m.string("🦀é").unwrap();
                // SAFETY: the spread source is a flat UTF-16 string rooted during the call.
                let result = unsafe { m.call(f, &[s, Value::NULL]) }.unwrap();
                m.collect(true);
                let words = elements(m, &result);
                assert_eq!(words.len(), 4);
                assert_eq!((words[0], words[3]), (NULL, NULL));
                for (word, expected) in [(words[1], "🦀"), (words[2], "é")] {
                    let Some(NativeCell::String(ch)) = m.vm.native_cell(word) else {
                        panic!("Missing spread character");
                    };
                    assert_eq!(ch.to_string_lossy(), expected);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_append_iterable_keeps_collection_order() {
        fixture(
            "(xs:unknown[]) { return [null, ...new Set(xs)]; }",
            |m, f| {
                let items = m
                    .array(&[Value::number(3.), Value::number(1.), Value::number(3.)])
                    .unwrap();
                // SAFETY: the Set constructor and spread receive only boxed integers.
                let result = unsafe { m.call(f, &[items]) }.unwrap();
                assert_eq!(elements(m, &result), [NULL, enc_i32(3), enc_i32(1)]);
            },
        );
        fixture(
            "(xs:[unknown, unknown][]) { const map = new Map(xs); return [...map.keys(), ...map.values(), ...map]; }",
            |m, f| {
                assert!(
                    m.image.uses(op::APPEND_MEMBERS)
                        && m.image.uses(op::APPEND_VALUES_OF_MAP)
                        && m.image.uses(op::APPEND_ITERABLE)
                );
                let a = m.array(&[Value::number(3.), Value::NULL]).unwrap();
                let b = m.array(&[Value::number(1.), Value::UNDEFINED]).unwrap();
                let items = m.array(&[a.clone(), b.clone()]).unwrap();
                // SAFETY: both entries are rooted boxed arrays with exactly two elements.
                let result = unsafe { m.call(f, &[items]) }.unwrap();
                m.collect(true);
                let words = elements(m, &result);
                assert_eq!(words.len(), 6);
                assert_eq!(&words[..4], &[enc_i32(3), enc_i32(1), NULL, UNDEF]);
                for (word, entry) in [(words[4], a), (words[5], b)] {
                    assert_ne!(word, entry.bits);
                    let Some(NativeCell::Array(pair)) = m.vm.native_cell(word) else {
                        panic!("Missing spread pair");
                    };
                    assert_eq!(pair.elements().collect::<Vec<_>>(), elements(m, &entry));
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn computed_array_from_maps_native_arrays_and_array_like_records() {
        fixture(
            "(a:unknown,k:string) { return Array[k](a, (x,i) => i); }",
            |m, f| {
                let key = m.string("from").unwrap();
                let items = m.array(&[Value::NULL, Value::UNDEFINED]).unwrap();
                let obj = m.object(&[("length", Value::number(2.))]).unwrap();
                let s = m.string("🦀é").unwrap();
                for value in [items, obj, s] {
                    // SAFETY: the source has plain indexed data and the mapper only returns its index.
                    let result = unsafe { m.call(f, &[value, key.clone()]) }.unwrap();
                    assert_eq!(elements(m, &result), [enc_i32(0), enc_i32(1)]);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn computed_array_searches_use_the_host_prototype() {
        fixture(
            "(a:unknown[], k:string, x:unknown, start:number) { return a[k](x,start); }",
            |m, f| {
                let nan = Value::number(f64::NAN);
                let zero = Value::number(0.);
                let a = m
                    .array(&[zero.clone(), nan.clone(), Value::number(-0.)])
                    .unwrap();
                for (method, x, start, expected) in [
                    ("indexOf", nan.clone(), 0., enc_i32(-1)),
                    ("includes", nan, 0., enc_bool(true)),
                    ("lastIndexOf", zero.clone(), -1., enc_i32(2)),
                    ("indexOf", zero.clone(), 1., enc_i32(2)),
                    ("lastIndexOf", zero, -4., enc_i32(-1)),
                ] {
                    let name = m.string(method).unwrap();
                    // SAFETY: the dynamic key selects a bound search method on a dense array.
                    let result =
                        unsafe { m.call(f, &[a.clone(), name, x, Value::number(start)]) }.unwrap();
                    assert_eq!(result.bits, expected, "{method}");
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn computed_array_methods_invoke_native_closures() {
        fixture(
            "(a:unknown[], k:string) { return a[k]((x, i) => i); }",
            |m, f| {
                let a = m.array(&[Value::NULL, Value::NULL, Value::NULL]).unwrap();
                for name in [
                    "map",
                    "forEach",
                    "filter",
                    "some",
                    "every",
                    "findIndex",
                    "findLastIndex",
                ] {
                    let key = m.string(name).unwrap();
                    // SAFETY: each method receives a boxed arrow function returning its second argument.
                    let result = unsafe { m.call(f, &[a.clone(), key]) }.unwrap();
                    match name {
                        "map" => {
                            assert_eq!(elements(m, &result), [enc_i32(0), enc_i32(1), enc_i32(2)])
                        }
                        "filter" => assert_eq!(elements(m, &result), [NULL, NULL]),
                        "some" => assert_eq!(result.as_bool(), Some(true)),
                        "every" => assert_eq!(result.as_bool(), Some(false)),
                        "findIndex" => assert_eq!(result.as_number(), Some(1.)),
                        "findLastIndex" => assert_eq!(result.as_number(), Some(2.)),
                        _ => assert!(result.is_undefined()),
                    }
                    m.collect(true);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn computed_map_rechecks_elements_and_supports_host_callbacks() {
        fixture(
            "(a:unknown[], k:string) { return a[k](Array.isArray); }",
            |m, f| {
                let inner = m.array(&[]).unwrap();
                let a = m.array(&[Value::NULL, inner]).unwrap();
                let key = m.string("map").unwrap();
                // SAFETY: Array.isArray is a bound host method and both elements are rooted.
                let result = unsafe { m.call(f, &[a, key]) }.unwrap();
                assert_eq!(elements(m, &result), [enc_bool(false), enc_bool(true)]);
            },
        );
        fixture(
            "(a:unknown[], k:string) { return a[k]((x,i,src) => { src.length=1; return x; }); }",
            |m, f| {
                let a = m.array(&[Value::NULL, Value::NULL, Value::NULL]).unwrap();
                let key = m.string("map").unwrap();
                // SAFETY: the callback only shortens the source's writable array storage.
                let result = unsafe { m.call(f, &[a.clone(), key]) }.unwrap();
                assert_eq!(elements(m, &result), [NULL, 0, 0]);
                assert_eq!(elements(m, &a), [NULL]);
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_literal_traces_boxed_values() {
        fixture("(x:unknown,y:unknown) { return [x,y]; }", |m, f| {
            let child = m.string("kept by the literal").unwrap();
            let ptr = child.bits;
            // SAFETY: this literal spills two boxed words to NewArray.
            let array = unsafe { m.call(f, &[child, Value::number(-0.)]) }.unwrap();
            m.collect(true);
            assert_eq!(elements(m, &array), [ptr, enc_f64(-0.)]);
            assert!(m.vm.native_cell(ptr).is_some());
            drop(array);
            m.collect(true);
            assert!(m.vm.native_cell(ptr).is_none());
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_constant_nested_arrays_have_fresh_owners() {
        fixture(
            "() { return [[7,9], [true,null], [1.5, , -0]]; }",
            |m, f| {
                assert!(m.image.uses(op::NEW_FROM_DATA));
                // SAFETY: the three constant literals use the image data table and the short array allocator.
                let first = unsafe { m.call(f, &[]) }.unwrap();
                let words = elements(m, &first);
                m.collect(true);
                let nested = words
                    .iter()
                    .map(|&ptr| {
                        let Some(NativeCell::Array(inner)) = m.vm.native_cell(ptr) else {
                            panic!("Missing nested array");
                        };
                        inner.elements().collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
                assert_eq!(nested[0], [enc_i32(7), enc_i32(9)]);
                assert_eq!(nested[1], [redjs::webapi::util::TRUE, NULL]);
                assert_eq!(nested[2], [enc_f64(1.5), 0, enc_f64(-0.)]);
                // SAFETY: repeat the same audited literal path while first is live.
                let second = unsafe { m.call(f, &[]) }.unwrap();
                let again = elements(m, &second);
                assert!(again.iter().all(|v| !words.contains(v)));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_wide_literal_and_numeric_values() {
        fixture(
            "(x:number, y:number){return [x, y, x, y, x, y, x];}",
            |m, f| {
                for x in [42., 0.125, -0., f64::NAN] {
                    // SAFETY: all seven spilled array arguments are numbers.
                    let array =
                        unsafe { m.call(f, &[Value::number(x), Value::number(-1.)]) }.unwrap();
                    let (x, y) = (enc_f64(x), enc_i32(-1));
                    assert_eq!(elements(m, &array), [x, y, x, y, x, y, x]);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_push_grows_and_slice_keeps_only_selected_cells() {
        fixture(
            "(a:unknown[], v:unknown) { a.push(v); return a.slice(-2); }",
            |m, f| {
                let a = m
                    .array(&[Value::NULL, Value::UNDEFINED, Value::number(4.)])
                    .unwrap();
                m.collect(true);
                let child = m.string("pushed").unwrap();
                let ptr = child.bits;
                // SAFETY: the receiver is a full pristine array, and both operations use the array stubs.
                let sub = unsafe { m.call(f, &[a.clone(), child]) }.unwrap();
                assert_eq!(elements(m, &a), [NULL, UNDEF, enc_i32(4), ptr]);
                assert_eq!(elements(m, &sub), [enc_i32(4), ptr]);
                drop(sub);
                m.collect(false);
                assert!(m.vm.native_cell(ptr).is_some());
                drop(a);
                m.collect(true);
                assert!(m.vm.native_cell(ptr).is_none());
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_repeated_push_to_a_profiled_array() {
        fixture(
            "(x:unknown,y:unknown) { const result = []; result.push(x,y); result.push(x,y); return result; }",
            |m, f| {
                for i in 0..64 {
                    // SAFETY: the empty array and two boxed push calls need no iterator or user callbacks.
                    let result =
                        unsafe { m.call(f, &[Value::number(i as f64), Value::NULL]) }.unwrap();
                    m.collect(false);
                    let x = enc_i32(i);
                    assert_eq!(elements(m, &result), [x, NULL, x, NULL]);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_queue_mutations_keep_reference_identity() {
        fixture(
            "(a:unknown[], x:unknown, y:unknown) {
            a.unshift(x,y);
            const removed = a.splice(-3,2,x);
            return [a.shift(), a.pop(), removed];
        }",
            |m, f| {
                let a = m
                    .array(&[Value::number(1.), Value::number(2.), Value::number(3.)])
                    .unwrap();
                let x = m.string("inserted").unwrap();
                let ptr = x.bits;
                m.collect(true);
                // SAFETY: a pristine array, constant splice bounds, and boxed arguments.
                let result = unsafe { m.call(f, &[a.clone(), x, Value::NULL]) }.unwrap();
                m.collect(true);
                let values = elements(m, &result);
                assert_eq!(elements(m, &a), [NULL, ptr]);
                assert_eq!(values[..2], [ptr, enc_i32(3)]);
                let Some(NativeCell::Array(removed)) = m.vm.native_cell(values[2]) else {
                    panic!("Missing splice result");
                };
                assert_eq!(
                    removed.elements().collect::<Vec<_>>(),
                    [enc_i32(1), enc_i32(2)]
                );
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn inline_pops_can_shrink_past_the_incremental_mark_cursor() {
        fixture(
            "(a:unknown[]) { while (a.length) a.pop(); return a; }",
            |m, f| {
                let a = m.array(&vec![Value::NULL; 16384]).unwrap();
                m.collect(true);
                m.vm.pause_native_scan(a.bits);
                // SAFETY: every pop is in bounds on a dense pristine array.
                let result = unsafe { m.call(f, std::slice::from_ref(&a)) }.unwrap();
                assert_eq!(a.bits, result.bits);
                assert!(elements(m, &a).is_empty());
                m.collect(true);
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn shared_string_array_literals_use_the_instance_constants() {
        fixture(
            r#"() { return ["север","юг","запад","восток","é","🦀","north","south"]; }"#,
            |m, f| {
                assert!(m.image.uses(op::NEW_FROM_DATA));
                // SAFETY: a constant boxed array references only strings from this image.
                let array = unsafe { m.call(f, &[]) }.unwrap();
                m.collect(true);
                let actual: Vec<_> = elements(m, &array)
                    .into_iter()
                    .map(|addr| {
                        let Some(NativeCell::String(s)) = m.vm.native_cell(addr) else {
                            panic!("Expected a literal string");
                        };
                        s.to_string_lossy()
                    })
                    .collect();
                assert_eq!(
                    actual,
                    [
                        "север",
                        "юг",
                        "запад",
                        "восток",
                        "é",
                        "🦀",
                        "north",
                        "south"
                    ]
                );
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_constructor_and_growing_store() {
        fixture(
            "(n:number, v:unknown) { const a = new Array(n); a[n+3] = v; return a; }",
            |m, f| {
                for n in [0, 2, 128, 8192] {
                    let child = m.string("inserted").unwrap();
                    let ptr = child.bits;
                    // SAFETY: these lengths and indices are bounded integers in a plain array.
                    let a = unsafe { m.call(f, &[Value::number(n as f64), child]) }.unwrap();
                    m.collect(true);
                    let words = elements(m, &a);
                    assert_eq!(words.len(), n + 4);
                    assert!(words[..n + 3].iter().all(|v| *v == 0));
                    assert_eq!(words[n + 3], ptr);
                    assert!(m.vm.native_cell(ptr).is_some());
                }
            },
        );
    }
}
