use super::{
    arrays, host::Bindings, numbers, objects, operations::calls, Calls, Header, Instance,
    NativeCell, OperationResult, RuntimeTable, Vm, ENTRY_COUNT,
};
use crate::aot::abi::{builtin, js, op, ty};
use crate::aot::cell::Words;
use crate::engine::{num, V};
use redjs::webapi::util::{dec_f64, enc_bool, enc_i32, UNDEF};

mod buffer;
mod codecs;
mod methods;
mod operations;

const PROTOTYPE: u32 = js::TYPED_ARRAY_PROTOTYPE;
const ARRAY_BUFFER: u32 = js::ARRAY_BUFFER;
const DATA_VIEW: u32 = js::DATA_VIEW;
const ARRAY_BUFFER_PROTO: u32 = js::ARRAY_BUFFER_PROTOTYPE;
const DATA_VIEW_PROTO: u32 = js::DATA_VIEW_PROTOTYPE;
const ARRAY_BUFFER_TYPE: u8 = ty::ARRAY_BUFFER;
const FIRST_TYPED_ARRAY_TYPE: u8 = ty::INT8_ARRAY;
const LAST_TYPED_ARRAY_TYPE: u8 = ty::BIG_UINT64_ARRAY;
const DATA_VIEW_TYPE: u8 = ty::DATA_VIEW;
const UINT8_KIND: u32 = 2;
const DATA_VIEW_KIND: u32 = 12;
fn getter(
    c: &mut Calls<'_>,
    class: &super::builtin::Class,
    id: u32,
    receiver: u64,
) -> Result<u64, String> {
    let Some(NativeCell::Host(o, _)) = c.vm.native_cell(receiver) else {
        return Err("Invalid buffer getter receiver.".into());
    };
    match (class.prototype, Header::kind(o[0])) {
        (Some(PROTOTYPE), FIRST_TYPED_ARRAY_TYPE..=LAST_TYPED_ARRAY_TYPE)
        | (Some(ARRAY_BUFFER_PROTO), ARRAY_BUFFER_TYPE)
        | (Some(DATA_VIEW_PROTO), DATA_VIEW_TYPE) => {}
        _ => return Err("Invalid buffer getter receiver.".into()),
    }
    let key = c.layout.intern(&c.image, class.method_name(id)?)?;
    property(c, receiver, key)?.ok_or_else(|| "Missing buffer property.".into())
}

struct ArrayBuffer;
#[skathi_macros::aot_class(ArrayBuffer)]
impl ArrayBuffer {
    #[constructor]
    #[dispatch]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        buffer::call(c, id, receiver, args)
    }

    #[getter(byteLength, detached, maxByteLength, resizable)]
    fn get(c: &mut Calls<'_>, id: u32, receiver: u64, _: &[u64]) -> Result<u64, String> {
        getter(c, &builtin::ArrayBuffer, id, receiver)
    }
}

struct DataView;
#[skathi_macros::aot_class(DataView)]
impl DataView {
    #[constructor]
    #[dispatch]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        buffer::call(c, id, receiver, args)
    }

    #[getter(buffer, byteLength, byteOffset)]
    fn get(c: &mut Calls<'_>, id: u32, receiver: u64, _: &[u64]) -> Result<u64, String> {
        getter(c, &builtin::DataView, id, receiver)
    }
}

struct TypedArray;
#[skathi_macros::aot_class(TypedArray)]
impl TypedArray {
    #[constructor]
    fn construct(_: &mut Calls<'_>, _: &[u64]) -> Result<u64, String> {
        Err("Use a concrete typed array constructor.".into())
    }

    #[getter(buffer, byteLength, byteOffset, length)]
    fn get(c: &mut Calls<'_>, id: u32, receiver: u64, _: &[u64]) -> Result<u64, String> {
        getter(c, &builtin::TypedArray, id, receiver)
    }

    #[static_method(from, of)]
    fn from(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let k = TYPES
            .iter()
            .find(|row| c.bindings.intrinsics[&row.class.id].bits == receiver)
            .ok_or("TypedArray.from and of require a typed array constructor.")?
            .kind;
        if id == js::TYPED_ARRAY_OF {
            return from_values(c, k, args);
        }
        from_source(c, k, args)
    }

    #[dispatch]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        methods::call(c, id, receiver, args)
    }
}

struct ViewKind {
    class: &'static super::builtin::Class,
    kind: u32,
    width: i32,
}
impl ViewKind {
    const fn new(class: &'static super::builtin::Class, kind: u32, width: i32) -> Self {
        Self { class, kind, width }
    }
}

// The operand of NewTypedArray uses JSC's order, while redjs assigns its own kind numbers.
const TYPES: [ViewKind; 12] = [
    ViewKind::new(&builtin::Int8Array, 1, 1),
    ViewKind::new(&builtin::Uint8Array, UINT8_KIND, 1),
    ViewKind::new(&builtin::Uint8ClampedArray, 3, 1),
    ViewKind::new(&builtin::Int16Array, 4, 2),
    ViewKind::new(&builtin::Uint16Array, 5, 2),
    ViewKind::new(&builtin::Int32Array, 6, 4),
    ViewKind::new(&builtin::Uint32Array, 7, 4),
    ViewKind::new(&builtin::Float16Array, 13, 2),
    ViewKind::new(&builtin::Float32Array, 8, 4),
    ViewKind::new(&builtin::Float64Array, 9, 8),
    ViewKind::new(&builtin::BigInt64Array, 10, 8),
    ViewKind::new(&builtin::BigUint64Array, 11, 8),
];

impl Instance<'_> {
    pub(super) fn bind_typed(&mut self) -> Result<(), String> {
        for id in [
            js::LINK_TIME_CONSTANT_ARRAY_FROM_FAST_WITHOUT_MAP_FN,
            js::LINK_TIME_CONSTANT_TYPED_ARRAY_FROM_FAST,
            js::LINK_TIME_CONSTANT_TYPED_ARRAY_LENGTH,
            js::LINK_TIME_CONSTANT_IS_TYPED_ARRAY_OUT_OF_BOUNDS,
        ] {
            let function = self.native_function(false, crate::engine::U)?;
            self.bindings.intrinsics.insert(id, function);
            self.bindings.handlers.insert(id, linked);
        }
        let length = self.layout.intern(&self.image, "length")?;
        let name = self.layout.intern(&self.image, "name")?;
        for method in builtin::DataView.methods {
            let arity = if method.name.starts_with("get") {
                1
            } else if method.name.starts_with("set") {
                2
            } else {
                continue;
            };
            let label = self.string(method.name)?;
            for (key, value) in [(length, enc_i32(arity)), (name, label.bits)] {
                self.intrinsic_property(method.id, key, value, super::descriptors::CONFIGURABLE);
            }
        }
        for method in builtin::TypedArray.methods {
            if method.id & super::host::GETTER != 0
                || matches!(method.name, "constructor" | "iterator" | "toString")
            {
                continue;
            }
            let arity = match method.name {
                "entries" | "keys" | "of" | "reverse" | "toLocaleString" | "toReversed"
                | "values" => 0,
                "copyWithin" | "slice" | "subarray" | "with" => 2,
                _ => 1,
            };
            let label = self.string(method.name)?;
            self.intrinsic_property(
                method.id,
                name,
                label.bits,
                super::descriptors::CONFIGURABLE,
            );
            self.intrinsic_property(
                method.id,
                length,
                enc_i32(arity),
                super::descriptors::CONFIGURABLE,
            );
        }
        let width_key = self.layout.intern(&self.image, "BYTES_PER_ELEMENT")?;
        for ViewKind { class, width, .. } in TYPES {
            self.member(class.prototype.unwrap(), "constructor", class.id)?;
            let label = self.string(class.name)?;
            self.intrinsic_property(class.id, name, label.bits, super::descriptors::CONFIGURABLE);
            for id in [class.id, class.prototype.unwrap()] {
                self.intrinsic_property(id, width_key, enc_i32(width), 0);
            }
        }
        Ok(())
    }
}

fn linked(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
    let first = args.first().copied().unwrap_or(UNDEF);
    match id {
        js::LINK_TIME_CONSTANT_TYPED_ARRAY_LENGTH => {
            let handle = view(c, first).ok_or("Expected a typed array.")?;
            Ok(enc_i32(checked_length(c, handle)? as i32))
        }
        js::LINK_TIME_CONSTANT_IS_TYPED_ARRAY_OUT_OF_BOUNDS => {
            let handle = view(c, first).ok_or("Expected a typed array.")?;
            Ok(enc_bool(c.vm.aot_view_kind(handle).is_none()))
        }
        _ => {
            let source = args.get(1).copied().unwrap_or(UNDEF);
            if !arrays::default_array_iterator(c, source)? {
                return Ok(UNDEF);
            }
            if id == js::LINK_TIME_CONSTANT_ARRAY_FROM_FAST_WITHOUT_MAP_FN {
                if first == c.bindings.intrinsics[&js::ARRAY].bits || first == UNDEF {
                    return arrays::from(c, &[source]);
                }
            } else if let Some(row) = TYPES
                .iter()
                .find(|r| c.bindings.intrinsics[&r.class.id].bits == first)
            {
                return from_array(c, row.kind, source);
            }
            Ok(UNDEF)
        }
    }
}

fn kind(ty: u32) -> Result<u32, String> {
    TYPES
        .get(ty.wrapping_sub(1) as usize)
        .map(|row| row.kind)
        .ok_or_else(|| format!("Unsupported AOT typed array kind {ty}."))
}

fn publish(words: &mut Words, info: &redjs::glue::RjsHeldBytes, mode: u64) {
    if info.kind == 0 {
        // JSArrayBuffer::m_impl points to an ArrayBuffer with shared at +32 and byte length at +48.
        words[2] = words.address() + 24;
        words[5] = info.data as u64;
        words[9] = info.byte_length;
    } else {
        words[2..6].copy_from_slice(&[info.data as u64, info.length, info.byte_offset, mode]);
    }
}

pub(crate) fn refresh_detached(vm: &mut Vm, affected: Vec<V>) -> Result<(), String> {
    super::callbacks::with_frame(vm, |c| refresh_views(c, affected))
}

fn refresh_views(c: &mut Calls<'_>, affected: Vec<V>) -> Result<(), String> {
    for v in affected {
        let Some(&bits) = c.vm.native_cells.wrappers.get(&v) else {
            continue;
        };
        let info =
            c.vm.pin_aot_typed(v)?
                .ok_or("Missing buffer after resize.")?;
        let mode = if info.kind == 0 {
            0
        } else {
            c.vm.aot_view_mode(v)
        };
        if let Some(NativeCell::Host(o, _)) = c.vm.native_cell_mut(bits) {
            publish(o, &info, mode);
        }
    }
    operations::refresh_mirrors(c)
}

pub(super) fn wrap(bindings: &Bindings, vm: &mut Vm, handle: V) -> Result<Option<u64>, String> {
    let Some(info) = vm.pin_aot_typed(handle)? else {
        return Ok(None);
    };
    let (ty, proto) = match info.kind {
        0 => (ARRAY_BUFFER_TYPE, ARRAY_BUFFER_PROTO),
        DATA_VIEW_KIND => (DATA_VIEW_TYPE, DATA_VIEW_PROTO),
        k => {
            let i = TYPES
                .iter()
                .position(|row| row.kind == k)
                .ok_or("Unknown typed array view.")?;
            (
                FIRST_TYPED_ARRAY_TYPE + i as u8,
                TYPES[i].class.prototype.unwrap(),
            )
        }
    };
    let mut words = Words::new(if ty == ARRAY_BUFFER_TYPE { 10 } else { 6 });
    words[0] = Header::typed(ty).bits();
    let mode = if ty == ARRAY_BUFFER_TYPE {
        0
    } else {
        vm.aot_view_mode(handle)
    };
    publish(&mut words, &info, mode);
    let address = vm.alloc_native(NativeCell::Host(words, handle))?.bits;
    vm.native_cells
        .prototypes
        .insert(address, bindings.intrinsics[&proto].bits);
    vm.bind_wrapper(handle, address);
    Ok(Some(address))
}

pub(super) fn view(c: &Calls<'_>, base: u64) -> Option<V> {
    view_of(c.vm.native_cell(base)?)
}

pub(super) fn view_of(cell: &NativeCell) -> Option<V> {
    match cell {
        NativeCell::Host(o, h)
            if matches!(
                Header::kind(o[0]),
                FIRST_TYPED_ARRAY_TYPE..=LAST_TYPED_ARRAY_TYPE
            ) =>
        {
            Some(*h)
        }
        _ => None,
    }
}

pub(super) fn checked_length(c: &Calls<'_>, handle: V) -> Result<usize, String> {
    c.vm.aot_view_kind(handle)
        .and_then(|_| c.vm.typed_len(handle))
        .ok_or_else(|| "The typed array is detached or out of bounds.".into())
}

pub(super) fn read(c: &mut Calls<'_>, handle: V, index: usize) -> Result<Option<u64>, String> {
    if let Some(value) = c.vm.aot_typed_get(handle, index) {
        return Ok(Some(value));
    }
    match c.vm.bigint_word(handle, index) {
        Some((kind, word)) => Ok(Some(super::bigint::from_word(c.vm, kind, word)?.bits)),
        _ => Ok(None),
    }
}

pub(super) fn write(c: &mut Calls<'_>, handle: V, index: usize, value: u64) -> Result<(), String> {
    if c.vm.bigint_view(handle) {
        let word = super::bigint::to_u64(c, value)?;
        c.vm.write_bigint(handle, index, word);
    } else {
        let number = numbers::coerce(c, value)?;
        c.vm.buffer_write(handle, index, number);
    }
    Ok(())
}

pub(super) fn property(c: &mut Calls<'_>, base: u64, key: u32) -> Result<Option<u64>, String> {
    let Some(NativeCell::Host(words, handle)) = c.vm.native_cell(base) else {
        return Ok(None);
    };
    let kind = Header::kind(words[0]);
    if !(ARRAY_BUFFER_TYPE..=DATA_VIEW_TYPE).contains(&kind) {
        return Ok(None);
    }
    let handle = *handle;
    let Some(name) = c.layout.name(&c.image, key) else {
        return Ok(None);
    };
    if (FIRST_TYPED_ARRAY_TYPE..=LAST_TYPED_ARRAY_TYPE).contains(&kind) {
        if name == "length" {
            return Ok(c.vm.typed_len(handle).map(|len| enc_i32(len as i32)));
        }
        if let Ok(index) = name.parse::<usize>()
            && index.to_string() == name
        {
            return read(c, handle, index);
        }
    }
    if kind == DATA_VIEW_TYPE
        && matches!(name.as_str(), "byteOffset" | "byteLength")
        && c.vm.aot_view_kind(handle).is_none()
    {
        return Err("The DataView is detached or out of bounds.".into());
    }
    if matches!(
        name.as_str(),
        "byteLength" | "byteOffset" | "buffer" | "maxByteLength" | "resizable" | "detached"
    ) && let Some(v) = c.vm.buffer_get(handle, &name)
    {
        return c.bindings.wrap(c.vm, v).map(Some);
    }
    Ok(None)
}

fn allocate(c: &mut Calls<'_>, k: u32, args: &[V]) -> Result<u64, String> {
    let handle = c.vm.aot_typed_new(k, args)?;
    c.bindings.wrap(c.vm, handle)
}

pub(super) fn output(c: &mut Calls<'_>, k: u32, len: usize) -> Result<(u64, V), String> {
    let bits = allocate(c, k, &[num(len as f64)])?;
    let handle = view(c, bits).ok_or("Missing AOT typed array.")?;
    Ok((bits, handle))
}

fn custom_species(c: &mut Calls<'_>, receiver: u64, k: u32) -> Result<Option<u64>, String> {
    let key = c.layout.intern(&c.image, "constructor")?;
    let ctor = objects::get(c, receiver, key)?.unwrap_or(UNDEF);
    if ctor == UNDEF {
        return Ok(None);
    }
    if !numbers::is_object(c, ctor) {
        return Err("A typed array constructor must be an object.".into());
    }
    let symbol = c.bindings.intrinsics[&js::SYMBOL_SPECIES].bits;
    let species = super::keyed::read(c, ctor, symbol)?;
    if matches!(species, UNDEF | redjs::webapi::util::NULL)
        || TYPES
            .iter()
            .any(|r| r.kind == k && c.bindings.intrinsics[&r.class.id].bits == species)
    {
        return Ok(None);
    }
    if !super::proxy::constructible(c, species) {
        return Err("The typed array species must be a constructor.".into());
    }
    Ok(Some(species))
}

fn construct_species(
    c: &mut Calls<'_>,
    ctor: u64,
    k: u32,
    args: &[u64],
    minimum: usize,
) -> Result<(u64, V), String> {
    let bits = super::classes::construct(c, ctor, ctor, args)?;
    let handle = view(c, bits).ok_or("The species constructor must return a typed array.")?;
    if checked_length(c, handle)? < minimum || c.vm.bigint_view(handle) != matches!(k, 10 | 11) {
        return Err("The species constructor returned an incompatible typed array.".into());
    }
    Ok((bits, handle))
}

pub(super) fn species_output(
    c: &mut Calls<'_>,
    receiver: u64,
    k: u32,
    len: usize,
) -> Result<(u64, V), String> {
    if let Some(ctor) = custom_species(c, receiver, k)? {
        construct_species(c, ctor, k, &[enc_i32(len as i32)], len)
    } else {
        output(c, k, len)
    }
}

pub(super) fn from_values(c: &mut Calls<'_>, k: u32, values: &[u64]) -> Result<u64, String> {
    let (bits, handle) = output(c, k, values.len())?;
    for (i, &v) in values.iter().enumerate() {
        write(c, handle, i, if v == 0 { UNDEF } else { v })?;
    }
    Ok(bits)
}

fn from_source(c: &mut Calls<'_>, k: u32, args: &[u64]) -> Result<u64, String> {
    let source = args.first().copied().unwrap_or(UNDEF);
    let mapper = args.get(1).copied().unwrap_or(UNDEF);
    let this = args.get(2).copied().unwrap_or(UNDEF);
    if mapper != UNDEF && !c.callable(mapper) {
        return Err("TypedArray.from requires a callable mapper.".into());
    }
    let values = arrays::ProtocolIterator::open(c, source)?
        .map(|iter| iter.collect(c, usize::MAX))
        .transpose()?;
    let len = match &values {
        Some(values) => values.len(),
        None => arrays::access::length(c, source)?,
    };
    let (bits, handle) = output(c, k, len)?;
    for i in 0..len {
        let mut item = match &values {
            Some(values) => values[i],
            None => arrays::access::element(c, source, i, false)?,
        };
        if mapper != UNDEF {
            item = c.host_call(mapper, this, &[item, enc_i32(i as i32)])?;
        }
        write(c, handle, i, item)?;
    }
    Ok(bits)
}

struct View;
#[skathi_macros::aot_class(
    Int8Array,
    Uint8Array,
    Uint8ClampedArray,
    Int16Array,
    Uint16Array,
    Int32Array,
    Uint32Array,
    Float16Array,
    Float32Array,
    Float64Array,
    BigInt64Array,
    BigUint64Array
)]
impl View {
    #[dispatch]
    fn codecs(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        codecs::call(c, id, receiver, args)
    }

    #[constructor]
    fn construct(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        let k = TYPES
            .iter()
            .find(|row| row.class.id == id)
            .ok_or("Unsupported typed array constructor.")?
            .kind;
        if let Some(&v) = args.first() {
            match c.vm.native_cell(v) {
                Some(&NativeCell::Host(_, h)) if c.vm.is_buffer(h) => {
                    let values = buffer::view_args(c, h, &args[1..])?;
                    return allocate(c, k, &values);
                }
                Some(&NativeCell::Host(_, h)) if view(c, v).is_some() => {
                    if c.vm.aot_view_kind(h).is_none() {
                        return Err("Cannot copy a detached or out-of-bounds typed array.".into());
                    }
                    return allocate(c, k, &[h]);
                }
                Some(NativeCell::String(_) | NativeCell::BigInt(_) | NativeCell::Symbol(_))
                | None => {
                    let len = buffer::index(c, v)?;
                    return allocate(c, k, &[num(len as f64)]);
                }
                Some(NativeCell::Array(_)) => return from_array(c, k, v),
                Some(_) => return from_source(c, k, &[v]),
            }
        }
        allocate(c, k, &[])
    }
}

type Ptr = *const *const RuntimeTable;
fn result(c: &mut Calls<'_>, r: Result<u64, String>) -> OperationResult {
    OperationResult {
        value: r.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn new(instance: Ptr, ty: u32, len: f64) -> OperationResult {
    // SAFETY: the allocating image owns this call context.
    let c = unsafe { calls(instance) };
    let r = kind(ty).and_then(|k| allocate(c, k, &[num(len)]));
    result(c, r)
}

fn from_array(c: &mut Calls<'_>, k: u32, source: u64) -> Result<u64, String> {
    if arrays::default_array_iterator(c, source)?
        && let Some(NativeCell::Array(a)) = c.vm.native_cell(source)
        && a.elements().all(|v| dec_f64(v).is_some() || v == UNDEF)
    {
        let values = a.elements().collect::<Vec<_>>();
        return from_values(c, k, &values);
    }
    from_source(c, k, &[source])
}

#[skathi_macros::aot_fn]
unsafe fn plain_array(instance: Ptr, source: u64, ty: u32) -> OperationResult {
    // SAFETY: the active image keeps its source array live.
    let c = unsafe { calls(instance) };
    let r = if matches!(c.vm.native_cell(source), Some(NativeCell::Array(_))) {
        kind(ty).and_then(|k| from_array(c, k, source))
    } else {
        Ok(0)
    };
    result(c, r)
}

#[skathi_macros::aot_fn]
unsafe fn copy_literal(instance: Ptr, data: *const u8, len: u32, buffer: u32) -> OperationResult {
    // SAFETY: the active image keeps literal bytes live throughout the call.
    let c = unsafe { calls(instance) };
    let r = if buffer != 0 {
        Err("Bun Buffer literals are unavailable in mini.".into())
    } else if len != 0 && data.is_null() {
        Err("Missing AOT byte literal.".into())
    } else {
        allocate(c, UINT8_KIND, &[num(len as f64)]).and_then(|bits| {
            let Some(NativeCell::Host(o, _)) = c.vm.native_cell(bits) else {
                return Err("Missing AOT byte array.".into());
            };
            if len != 0 {
                // SAFETY: the trusted literal has len bytes, and the fresh Uint8Array owns len writable bytes.
                unsafe { std::ptr::copy_nonoverlapping(data, o[2] as *mut u8, len as usize) };
            }
            Ok(bits)
        })
    };
    result(c, r)
}

#[skathi_macros::aot_fn]
unsafe fn put(instance: Ptr, address: u64, index: u64, value: f64) {
    // SAFETY: the view is rooted by the current AOT frame.
    let c = unsafe { calls(instance) };
    if let Some(handle) = view(c, address) {
        c.vm.buffer_write(handle, index as usize, value);
    } else {
        c.fail("Expected a writable AOT typed array.".into());
    }
}

#[skathi_macros::aot_fn]
unsafe fn length(view: *const u64) -> u64 {
    // SAFETY: this leaf operation receives a live JSArrayBufferView without an instance.
    unsafe { view.add(3).read() }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    operations::install(slots);
    slots[op::NEW_TYPED_ARRAY] = new as *const ();
    slots[op::COPY_BYTE_LITERAL] = copy_literal as *const ();
    slots[op::TYPED_ARRAY_PUT] = put as *const ();
    slots[op::TYPED_ARRAY_LENGTH] = length as *const ();
    slots[op::TYPED_ARRAY_OF_PLAIN_ARRAY] = plain_array as *const ();
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod basic_tests {
    use super::*;
    use crate::aot::entry::{tests::fixture, Value};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn typed_array_resizes_during_argument_conversion() {
        fixture(
            r#"(fill:string, copy:string) {
                const buf = new ArrayBuffer(2,{maxByteLength:6});
                const t = new Uint8Array(buf);
                t[fill](7, {valueOf(){buf.resize(4);return 0;}});
                const filled = t.join();
                buf.resize(6);
                t.set([1,2,3,4,5,6]);
                t[copy](0, {valueOf(){buf.resize(4);return 3;}});
                const copied = t.join();
                t[copy](0, {valueOf(){buf.resize(2);return 3;}});
                return filled + "|" + copied + "|" + t.join();
            }"#,
            |m, f| {
                let args = [m.string("fill").unwrap(), m.string("copyWithin").unwrap()];
                // SAFETY: the entry accesses a length-tracking view through checked methods.
                let result = unsafe { m.call(f, &args) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "7,7,0,0|4,2,3,4|4,2");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn typed_array_detach_invalidates_methods_and_iterators_but_not_callback_count() {
        fixture(
            r#"(set:string, values:string, each:string) {
                const t = new Uint8Array([1,2]);
                const it = t[values]();
                it.next();
                let sum = 0;
                t[each]((v,i) => { if (!i) t.buffer.transfer(); sum += v === undefined ? 10 : v; });
                try { it.next(); } catch { sum += 20; }
                const s = new Uint8Array(2);
                try { s[set]([7],{valueOf(){s.buffer.transfer();return 0;}}); }
                catch { sum += 40; }
                return sum;
            }"#,
            |m, f| {
                let set = m.string("set").unwrap();
                let each = m.string("forEach").unwrap();
                for method in ["keys", "values", "entries"] {
                    let name = m.string(method).unwrap();
                    // SAFETY: only checked methods access the views after detachment.
                    let result = unsafe { m.call(f, &[set.clone(), name, each.clone()]) }.unwrap();
                    assert_eq!(result.bits, enc_i32(71), "{method}");
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn typed_array_from_and_map_convert_each_result_before_the_next_mapping() {
        fixture(
            r#"(map:string, from:string) {
                let n = 0;
                const shared = {valueOf(){return n;}};
                const mapper = (_:number,i:number) => { n = i + 1; return shared as unknown as number; };
                const a = [1,2];
                const b = Uint8Array.from(a,mapper);
                const d = b[map](mapper);
                const e = Uint8Array[from](a,mapper);
                const copy = Uint8Array.from(a);
                a[Symbol.iterator] = () => [9].values();
                const empty = new Uint8Array({} as ArrayLike<number>);
                return [b.join(),d.join(),e.join(),copy.join(),new Uint8Array(a).join(),empty.length].join("|");
            }"#,
            |m, f| {
                let keys = [m.string("map").unwrap(), m.string("from").unwrap()];
                // SAFETY: each output is a fresh owned Uint8Array.
                let result = unsafe { m.call(f, &keys) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "1,2|1,2|1,2|1,2|9|0");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_typed_array_base64_lookup_shares_redjs_bytes() {
        fixture(
            r#"() { const t = new Uint8Array(128).fill(255); const abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"; for(let j=0;j<64;j++) t[abc.charCodeAt(j)] = j; return t; }"#,
            |m, f| {
                assert!(
                    m.image.uses(op::NEW_TYPED_ARRAY)
                        && m.image.uses(op::TYPED_ARRAY_PUT)
                        && m.image.uses(op::TYPED_ARRAY_LENGTH)
                );
                // SAFETY: the loop uses ASCII indices in a freshly allocated 128-byte view.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                m.collect(true);
                let handle = m.vm.host_value(result.bits).unwrap();
                let info = m.vm.pin_aot_typed(handle).unwrap().unwrap();
                assert_eq!((info.kind, info.length, info.byte_offset), (2, 128, 0));
                let Some(NativeCell::Host(words, _)) = m.vm.native_cell(result.bits) else {
                    panic!("Expected a Uint8Array view")
                };
                assert_eq!(words[2], info.data as u64);
                assert_eq!((words[0] >> 40) as u8, 52);
                for (i, value) in [
                    (0, 255),
                    (65, 0),
                    (90, 25),
                    (97, 26),
                    (43, 62),
                    (47, 63),
                    (127, 255),
                ] {
                    assert_eq!(m.vm.aot_typed_get(handle, i), Some(enc_i32(value)));
                }
                m.vm.buffer_write(handle, 0, 259.);
                // SAFETY: the handle and its pinned backing store are rooted by result.
                assert_eq!(unsafe { info.data.cast::<u8>().read() }, 3);
                drop(result);
                m.collect(true);
                assert!(m.vm.aot_typed_get(handle, 0).is_none());
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_typed_array_byte_literals_are_independent() {
        fixture(r#"() { return Uint8Array.fromHex("61ff00"); }"#, |m, f| {
            assert!(m.image.uses(op::COPY_BYTE_LITERAL));
            // SAFETY: this literal copies three bytes from the same immutable AOT image.
            let a = unsafe { m.call(f, &[]) }.unwrap();
            let first = m.vm.host_value(a.bits).unwrap();
            m.vm.buffer_write(first, 0, 0.);
            // SAFETY: the previous call cannot overwrite the image's literal bytes.
            let b = unsafe { m.call(f, &[]) }.unwrap();
            let second = m.vm.host_value(b.bits).unwrap();
            assert_ne!(first, second);
            assert_eq!(m.vm.aot_typed_get(first, 0), Some(enc_i32(0)));
            for (index, byte) in [97, 255, 0].into_iter().enumerate() {
                assert_eq!(m.vm.aot_typed_get(second, index), Some(enc_i32(byte)));
            }
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_typed_array_dynamic_fill_clips_negative_end() {
        fixture(
            "(k:string) { const t = new Uint8Array(6); t[k](260,1,-1); return [t[0],t[1],t[5],t.length,t.byteLength,t.byteOffset]; }",
            |m, f| {
                let key = m.string("fill").unwrap();
                // SAFETY: the entry reads a bounded range of an owned typed array.
                let result = unsafe { m.call(f, &[key]) }.unwrap();
                let Some(NativeCell::Array(a)) = m.vm.native_cell(result.bits) else {
                    panic!("Expected an array result");
                };
                assert_eq!(
                    a.elements().collect::<Vec<_>>(),
                    [0, 4, 0, 6, 6, 0].map(enc_i32)
                );
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_typed_array_copies_plain_arrays() {
        fixture("(xs:number[]) { return new Uint8Array(xs); }", |m, f| {
            assert!(m.image.uses(op::TYPED_ARRAY_OF_PLAIN_ARRAY));
            let input = m.array(&[Value::number(-1.), Value::number(257.)]).unwrap();
            // SAFETY: the source is a rooted, two-element array of integers.
            let result = unsafe { m.call(f, &[input]) }.unwrap();
            let handle = m.vm.host_value(result.bits).unwrap();
            assert_eq!(m.vm.aot_typed_get(handle, 0), Some(enc_i32(255)));
            assert_eq!(m.vm.aot_typed_get(handle, 1), Some(enc_i32(1)));
            assert_eq!(m.vm.aot_typed_get(handle, 2), None);
        });
    }
}
