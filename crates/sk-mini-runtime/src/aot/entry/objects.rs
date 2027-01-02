use super::{descriptors, operations::calls, proxy};
use super::{
    Calls, Closure, Header, Image, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::{js, op, ty};
use crate::aot::cell::Words;
use crate::aot::{range, word, PROGRAM_TABLES};

mod access;
pub(super) use access::{boxed_offset, resolved_own, FieldCache};
mod extension;
mod fields;
mod leaf;
pub(super) mod lookup;
pub(super) use fields::Slot;
pub(super) use fields::{encode_cell, references, MIN_CELL};

const LAYOUTS: usize = 68 + 2 * 8;
const ALLOCATION_ROWS: usize = 68 + 5 * 8;
const ALLOCATION_FORMS: usize = 68 + 6 * 8;
const ENVIRONMENT: u8 = 3;
const CLOSURE: u8 = 4;
const SHAPE_MARK: u32 = 1 << 23;

pub(super) fn shape(o: &Words) -> u32 {
    ((o[1] >> 32) as u32 | SHAPE_MARK).wrapping_neg()
}

pub(super) fn layout<'a>(image: &Image<'a>, shape: u32) -> Result<&'a [u8], String> {
    let program = image.section(PROGRAM_TABLES).unwrap();
    let record = range(program, LAYOUTS, 4)
        .and_then(|table| table.chunks_exact(4).nth(shape as usize))
        .and_then(|at| program.get(word(at, 0) as usize..))
        .filter(|data| data.len() >= 28 && shape != 0 && word(data, 8) == shape)
        .ok_or("Invalid AOT shape layout.")?;
    Ok(record)
}

pub(super) fn fields<'a>(image: &Image<'a>, shape: u32) -> Result<&'a [u8], String> {
    let record = layout(image, shape)?;
    let count = word(record, 16) as u16 as usize;
    record
        .get(32..32 + count * 12)
        .ok_or_else(|| "Invalid AOT field records.".into())
}

pub(super) struct Allocation {
    header: Header,
    constructed: bool,
    order_and_shape: u64,
    len: usize,
    kind: u8,
    narrow: Vec<u32>,
    empty_slots: Vec<Slot>,
}

impl Allocation {
    fn narrow_fields(program: &[u8], record: &[u8], len: usize) -> Result<Vec<u32>, String> {
        let (_, offsets) = references(program, record)?;
        let first = if record[0] & 15 == ENVIRONMENT { 8 } else { 16 };
        let mut narrow = Vec::with_capacity(offsets.len() / 4);
        for entry in offsets.chunks_exact(4) {
            let offset = word(entry, 0);
            if offset < first || !offset.is_multiple_of(4) || offset as usize >= len * 8 {
                return Err("Invalid narrow reference in AOT object.".into());
            }
            narrow.push(offset);
        }
        Ok(narrow)
    }

    fn read(c: &mut Calls<'_>, number: u32) -> Result<Self, String> {
        let p = c.image.section(PROGRAM_TABLES).unwrap();
        let row = range(p, ALLOCATION_ROWS, 6)
            .and_then(|rows| rows.chunks_exact(6).nth(number as usize))
            .ok_or("Unknown AOT allocation site.")?;
        let shape = word(row, 0) & 0xff_ffff;
        let form_id = word(row, 2) >> 8;
        let form = range(p, ALLOCATION_FORMS, 10)
            .and_then(|forms| forms.chunks_exact(10).nth(form_id as usize))
            .ok_or("Unknown AOT allocation form.")?;
        let len = (word(form, 6) >> 16 | u32::from(form[7] >> 2) << 16) as usize;
        let record = layout(&c.image, shape)?;
        let kind = record[0] & 15;
        let narrow = if kind == CLOSURE {
            Vec::new()
        } else {
            Self::narrow_fields(p, record, len)?
        };
        let mut empty_slots = Vec::new();
        let mut order_and_shape = 0;
        let header = if shape >= word(p, 32) {
            if len == 0 || len * 8 < word(record, 16) as usize {
                return Err("Truncated AOT environment or function.".into());
            }
            match kind {
                ENVIRONMENT => Header::environment(shape),
                CLOSURE => Header::full_closure(),
                _ => return Err(format!("Unsupported AOT environment kind {kind}.")),
            }
        } else {
            if !(2..=u16::MAX as usize).contains(&len)
                || len * 8 < word(record, 12) as usize
                || matches!(kind, ENVIRONMENT | CLOSURE)
            {
                return Err("Invalid AOT object size or kind.".into());
            }
            let mut keys = vec![0; len - 2];
            // Optional fields outside the cell may have no storage at birth.
            let flags = word(record, 0);
            let mut extension = 0;
            let empty_extension = if flags & (1 << 29) != 0 {
                let end = (p.len() - record.len())
                    .checked_sub(4 * ((flags >> 28) as usize & 1))
                    .filter(|&n| n >= 16)
                    .ok_or("Truncated AOT extension layout.")?;
                extension = word(p, end - 16);
                let offset = (extension & 0xff_ffff) as usize;
                if offset < 16 || !offset.is_multiple_of(4) || offset + 4 > len * 8 {
                    return Err("Invalid AOT extension offset.".into());
                }
                p[end - 8..end] == [0; 8]
            } else {
                false
            };
            for f in fields(&c.image, shape)?.chunks_exact(12) {
                if f[4] & 3 == 3 && f[3] & 1 == 0 && empty_extension {
                    continue;
                }
                let slot = Slot::parse(f, len)?;
                // Cached stores write a full JSValue without checking the field type.
                if f[3] & 0x21 == 0x21
                    && f[4] & 0x41 == 0
                    && f[5] & 0x40 == 0
                    && let Some(index) = slot.boxed_word()
                {
                    keys[index - 2] = word(f, 0) & 0xff_ffff;
                }
                if slot.needs_absent_marker() {
                    empty_slots.push(slot);
                }
            }
            let unmarked = if form[7] & 1 != 0 {
                !SHAPE_MARK
            } else {
                u32::MAX
            };
            order_and_shape =
                u64::from(shape.wrapping_neg() & unmarked) << 32 | u64::from(word(form, 0));
            c.layout.compiled_header(record, keys, extension)?
        };
        Ok(Self {
            header,
            constructed: form[7] & 2 != 0,
            kind,
            len,
            order_and_shape,
            narrow,
            empty_slots,
        })
    }

    fn for_site<'a>(c: &'a mut Calls<'_>, number: u32) -> Result<&'a Self, String> {
        let index = number as usize % c.constants.allocations.len();
        if !matches!(&c.constants.allocations[index], Some((site, _)) if *site == number) {
            let allocation = Self::read(c, number)?;
            c.constants.allocations[index] = Some((number, allocation));
        }
        Ok(&c.constants.allocations[index].as_ref().unwrap().1)
    }

    fn allocate(c: &mut Calls<'_>, number: u32, body: Option<&[u8]>) -> Result<u64, String> {
        let allocation = Self::for_site(c, number)?;
        let constructed = allocation.constructed;
        let cell = allocation.cell(body)?;
        // A constructor's prototype can change between allocations at the same site.
        let parent = if constructed {
            super::classes::allocation_prototype(c, number)?
        } else {
            None
        };
        let address = c.vm.alloc_image_cell(cell)?;
        #[cfg(feature = "gc-profile")]
        c.vm.record_allocation_site(address, number);
        if let Some(proto) = parent {
            super::classes::set_parent(c, address, proto)?;
        }
        Ok(address)
    }

    fn cell(&self, body: Option<&[u8]>) -> Result<NativeCell, String> {
        if self.kind == CLOSURE {
            if body.is_some() {
                return Err("Unsupported template for an AOT function.".into());
            }
            return Closure::uninitialized_full(self.len).map(NativeCell::Closure);
        }
        let first = if self.kind == ENVIRONMENT { 1 } else { 2 };
        let mut words = Words::new(self.len);
        words[0] = self.header.bits();
        words.narrow_fields(self.narrow.clone());
        if first == 2 {
            words[1] = self.order_and_shape;
        }
        if let Some(data) = body {
            let values = data
                .get(..(self.len - first) * 8)
                .ok_or("Truncated AOT allocation template.")?;
            for (slot, bytes) in words[first..].iter_mut().zip(values.as_chunks::<8>().0) {
                *slot = u64::from_le_bytes(*bytes);
            }
        } else {
            for slot in &self.empty_slots {
                slot.write(&mut words, 0)?;
            }
        }
        Ok(NativeCell::Object(words))
    }
}

pub(super) fn allocate(c: &mut Calls<'_>, number: u32) -> Result<u64, String> {
    Allocation::allocate(c, number, None)
}

pub(super) fn set_field(
    c: &mut Calls<'_>,
    base: u64,
    index: u16,
    value: u64,
) -> Result<(), String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(base) else {
        return Err("Expected an AOT object for an inline field.".into());
    };
    if Header::kind(o[0]) != ty::COMPILED_OBJECT {
        return Err("Expected a compiled AOT object for an inline field.".into());
    }
    let field = fields(&c.image, shape(o))?
        .chunks_exact(12)
        .nth(index as usize)
        .ok_or("Unknown AOT field index.")?;
    Slot::parse(field, o.len())?.write(o, value)
}

type InstancePtr = *const *const RuntimeTable;

#[skathi_macros::aot_fn]
unsafe fn allocate_slow(instance: InstancePtr, number: u32) -> u64 {
    // SAFETY: the allocating stub has stopped the mutator for this instance.
    let c = unsafe { calls(instance) };
    allocate(c, number).unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn allocate_template(instance: InstancePtr, number: u32, body: usize) -> u64 {
    // SAFETY: the instance owns this mapped image for the duration of the request.
    let c = unsafe { calls(instance) };
    let offset = body.wrapping_sub(c.vm.code.0 as usize);
    let result = c
        .image
        .code()
        .get(offset..)
        .ok_or_else(|| "AOT template outside the image.".to_string())
        .and_then(|bytes| Allocation::allocate(c, number, Some(bytes)));
    result.unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn allocation_header(instance: InstancePtr, number: u32) -> u64 {
    // SAFETY: the requesting stub belongs to this instance.
    let c = unsafe { calls(instance) };
    Allocation::for_site(c, number)
        .map(|a| a.header.bits())
        .unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn dictionary(instance: InstancePtr) -> u64 {
    // SAFETY: the requesting stub belongs to this instance.
    let c = unsafe { calls(instance) };
    c.layout
        .object(None, vec![], &[])
        .and_then(|o| c.vm.alloc_native(NativeCell::Object(o)))
        .map(|v| v.bits)
        .unwrap_or_else(|e| c.fail(e))
}

pub(super) fn index(c: &Calls<'_>, key: u32) -> Option<usize> {
    index_name(&c.layout.name_ref(&c.image, key)?)
}

pub(super) fn index_name(text: &str) -> Option<usize> {
    let i = text.parse::<u32>().ok()?;
    (i != u32::MAX && (text == "0" || !text.starts_with(['+', '0']))).then_some(i as usize)
}

pub(super) fn own_data(c: &Calls<'_>, base: u64, key: u32) -> Option<u64> {
    let value = own(c, base, key).ok()??;
    descriptors::accessor_for(c, base, key, value)
        .is_none()
        .then_some(value)
}

pub(super) fn own(c: &Calls<'_>, base: u64, key: u32) -> Result<Option<u64>, String> {
    own_from(c, base, key, c.vm.native_cell(base))
}

pub(super) fn own_from(
    c: &Calls<'_>,
    base: u64,
    key: u32,
    receiver: Option<&NativeCell>,
) -> Result<Option<u64>, String> {
    let Some(cell) = receiver else {
        c.vm.native_cells.check_lifetime(base)?;
        if redjs::webapi::util::dec_f64(base).is_some()
            || matches!(base, redjs::webapi::util::TRUE | redjs::webapi::util::FALSE)
        {
            return Ok(None);
        }
        return Err(format!(
            "Cannot read AOT property {:?} on {}{}.",
            c.layout
                .name(&c.image, key)
                .unwrap_or_else(|| key.to_string()),
            match base {
                UNDEF => "undefined",
                redjs::webapi::util::NULL => "null",
                _ => "this receiver",
            },
            c.layout
                .last_miss
                .and_then(|k| c.layout.name(&c.image, k))
                .map(|k| format!(" after unresolved property {k:?}"))
                .unwrap_or_default()
        ));
    };
    if base == c.globals.object.bits {
        return Ok(c.globals.get(key));
    }
    if let Some(value) = super::module::export(c, base, key) {
        return value.map(Some);
    }
    match cell {
        NativeCell::Object(o) => {
            let kind = Header::kind(o[0]);
            match kind {
                ty::PROXY_OBJECT => {
                    return Err(
                        "Proxy property lookup requires a checked descriptor operation.".into(),
                    );
                }
                ty::REG_EXP_OBJECT
                    if c.layout.name_ref(&c.image, key).as_deref() == Some("lastIndex") =>
                {
                    return Ok(Some(o[3]));
                }
                ty::DIRECT_ARGUMENTS
                    if let Some(slot) = super::arguments::mapped_slot(c, o, key) =>
                {
                    return Ok(Some(o[slot]));
                }
                ty::COMPILED_OBJECT
                    if o[1] & access::FIELD_OUTSIDE_SLOT != 0
                        && let Some(value) = access::extra(c, base, key) =>
                {
                    return Ok(Some(value));
                }
                _ => {}
            }
            if let Some(i) = c.layout.slot(o[0] as u32, key)
                && o[i] != 0
            {
                return Ok(Some(o[i]));
            }
            if kind == ty::COMPILED_OBJECT {
                if let Some(ext) = &o.extension
                    && let Some(slot) = extension::find(c, o, key)?
                {
                    return slot.read(&ext.words);
                }
                if let Some(slot) = Slot::find(c, o, key)? {
                    return slot.read(o);
                }
            }
        }
        NativeCell::Host(o, _) => {
            if let Some(handle) = super::typed::view_of(cell)
                && let Some(i) = descriptors::typed_index(c, key)
            {
                return Ok(c.vm.aot_typed_get(handle, i));
            }
            if let Some(i) = c.layout.slot(o[0] as u32, key)
                && o[i] != 0
            {
                return Ok(Some(o[i]));
            }
        }
        NativeCell::Boxed(o) if let Some((value, _)) = super::boxed::own(c, o, key) => {
            return Ok(Some(value));
        }
        NativeCell::Array(_) | NativeCell::String(_) => {
            if let Some(name) = c.layout.name_ref(&c.image, key) {
                if name == "length" {
                    return Ok(super::keyed::length_of(cell));
                }
                if let NativeCell::Array(a) = cell
                    && let Some(i) = index_name(&name)
                {
                    if a.accessor(i).is_some() {
                        return Ok(Some(UNDEF));
                    }
                    return Ok(a.element(i).filter(|v| *v != 0));
                }
            }
        }
        _ => {}
    }
    Ok(access::extra(c, base, key))
}

pub(super) fn parent(c: &Calls<'_>, base: u64) -> u64 {
    let mut target = base;
    loop {
        let cell = c.vm.native_cell(target);
        let Some(p) = cell.and_then(proxy::from_cell) else {
            return target_parent(c, target, cell);
        };
        target = p.target;
    }
}

pub(super) fn target_parent(c: &Calls<'_>, base: u64, cell: Option<&NativeCell>) -> u64 {
    use super::intrinsics::{ARRAY_PROTOTYPE, FUNCTION_PROTOTYPE, OBJECT_PROTOTYPE};
    if let Some(&next) = c.vm.native_cells.prototypes.get(&base) {
        return next;
    }
    let id = match cell {
        None if redjs::webapi::util::dec_f64(base).is_some() => js::NUMBER_PROTOTYPE,
        None if matches!(base, redjs::webapi::util::TRUE | redjs::webapi::util::FALSE) => {
            js::BOOLEAN_PROTOTYPE
        }
        Some(NativeCell::String(_)) => js::STRING_PROTOTYPE,
        Some(NativeCell::BigInt(_)) => super::bigint::PROTO,
        Some(NativeCell::Array(_)) if base != c.bindings.intrinsics[&ARRAY_PROTOTYPE].bits => {
            ARRAY_PROTOTYPE
        }
        Some(NativeCell::Closure(_) | NativeCell::Method(..) | NativeCell::Bound(_)) => {
            FUNCTION_PROTOTYPE
        }
        _ => OBJECT_PROTOTYPE,
    };
    c.bindings.intrinsics[&id].bits
}

pub(super) fn get(c: &mut Calls<'_>, base: u64, key: u32) -> Result<Option<u64>, String> {
    let result = resolve(c, base, key, true, base)?;
    if result.is_none() {
        c.layout.last_miss = Some(key);
    }
    Ok(result)
}

pub(super) fn has(c: &mut Calls<'_>, base: u64, key: u32) -> Result<bool, String> {
    Ok(resolve(c, base, key, false, base)?.is_some())
}

fn needs_dynamic_lookup(c: &Calls<'_>, base: u64, cell: Option<&NativeCell>) -> bool {
    base == c.globals.object.bits
        || matches!(
            cell,
            Some(NativeCell::Host(..) | NativeCell::Method(..) | NativeCell::Closure(_))
        )
}

pub(super) fn resolve(
    c: &mut Calls<'_>,
    mut base: u64,
    key: u32,
    read: bool,
    receiver: u64,
) -> Result<Option<u64>, String> {
    for _ in 0..256 {
        let mut cell = c.vm.native_cell(base);
        if let Some(p) = cell.and_then(proxy::from_cell) {
            if read {
                if let Some(value) = p.get(c, key, receiver)? {
                    return Ok(Some(value));
                }
            } else if let Some(present) = p.has(c, key)? {
                return Ok(present.then_some(UNDEF));
            }
            base = p.target;
            continue;
        }
        if let Some(handle) = cell.and_then(super::typed::view_of)
            && let Some(index) = descriptors::typed_index(c, key)
        {
            return super::typed::read(c, handle, index);
        }
        let result = own_from(c, base, key, cell);
        if !matches!(result, Ok(None)) || needs_dynamic_lookup(c, base, cell) {
            let resolved = match result {
                Ok(Some(value)) => Some(value),
                other => access::resolved_named(c, base, key, other)?,
            };
            if let Some(value) = resolved {
                if read && let Some([get, _]) = descriptors::accessor_for(c, base, key, value) {
                    if get == UNDEF {
                        return Ok(Some(UNDEF));
                    }
                    return c.host_call(get, receiver, &[]).map(Some);
                }
                return Ok(Some(value));
            }
            if !read
                && let Some(&NativeCell::Host(_, handle)) = c.vm.native_cell(base)
                && let Some(name) = c.layout.name(&c.image, key)
                && let Some(present) = c.vm.host_proxy_has(handle, &name)?
            {
                return Ok(present.then_some(UNDEF));
            }
            if base == c.globals.object.bits
                && let Some(name) = c.layout.name(&c.image, key)
                && let Some(value) = c.vm.host_lazy_global(&name)?
            {
                return Ok(Some(c.bindings.wrap(c.vm, value)?));
            }
            if let Some(value) = super::typed::property(c, base, key)? {
                return Ok(Some(value));
            }
            if let Some(&NativeCell::Host(_, handle) | &NativeCell::Method(_, handle)) =
                c.vm.native_cell(base)
                && handle != crate::engine::U
                && let Some(value) = c.host_get(handle, key)?
            {
                return Ok(Some(value));
            }
            cell = c.vm.native_cell(base);
        }
        if base == c.bindings.intrinsics[&super::intrinsics::OBJECT_PROTOTYPE].bits
            && c.layout.name_ref(&c.image, key).as_deref() == Some("__proto__")
        {
            return Ok(Some(parent(c, receiver)));
        }
        let next = target_parent(c, base, cell);
        if next == redjs::webapi::util::NULL {
            return Ok(None);
        }
        base = next;
    }
    Err("AOT prototype chain is cyclic or too long.".into())
}

pub(super) fn put(c: &mut Calls<'_>, base: u64, key: u32, value: u64) -> Result<(), String> {
    assign(c, base, key, value, true)
}

pub(super) fn assign(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
    value: u64,
    strict: bool,
) -> Result<(), String> {
    if overwrite(c, base, key, value).is_some() {
        return Ok(());
    }
    let target = super::boxed::object(c, base)?;
    if !set(c, target, key, value, base)? && strict {
        return Err(format!(
            "Cannot assign to read-only AOT property {:?}.",
            c.layout
                .name(&c.image, key)
                .unwrap_or_else(|| key.to_string())
        ));
    }
    Ok(())
}

fn overwrite(c: &mut Calls<'_>, base: u64, key: u32, value: u64) -> Option<()> {
    let cell @ NativeCell::Object(o) = c.vm.native_cell(base)? else {
        return None;
    };
    if Header::kind(o[0]) != ty::FINAL_OBJECT
        || base == c.globals.object.bits
        || c.is_namespace(base)
    {
        return None;
    }
    let slot = c.layout.slot(o[0] as u32, key);
    let old = match slot {
        Some(i) => o[i],
        None => access::extra(c, base, key)?,
    };
    if old == 0 || !descriptors::writable_data(c, base, key, Some(cell), old) {
        return None;
    }
    if let Some(i) = slot {
        let NativeCell::Object(o) = c.vm.native_cell_mut(base)? else {
            return None;
        };
        o[i] = value;
    } else {
        *c.vm.native_cells.members.get_mut(&base)?.get_mut(&key)? = value;
        c.vm.native_store(base);
    }
    Some(())
}

pub(super) fn set(
    c: &mut Calls<'_>,
    mut base: u64,
    key: u32,
    value: u64,
    receiver: u64,
) -> Result<bool, String> {
    let mut target = descriptors::write_target(c, base, key)?;
    for level in 0..256 {
        let descriptors::WriteTarget::Trap(p) = target else {
            break;
        };
        if level == 255 {
            return Err("AOT Proxy write chain is cyclic or too long.".into());
        }
        if let Some(ok) = p.set(c, key, value, receiver)? {
            return Ok(ok);
        }
        base = p.target;
        target = descriptors::write_target(c, base, key)?;
    }
    if c.layout.lookup(&c.image, "__proto__") == Some(key) && own(c, base, key)?.is_none() {
        let mut ancestor = parent(c, base);
        for _ in 0..256 {
            if ancestor == redjs::webapi::util::NULL || own(c, ancestor, key)?.is_some() {
                break;
            }
            if ancestor == c.bindings.intrinsics[&super::intrinsics::OBJECT_PROTOTYPE].bits {
                if super::numbers::is_object(c, receiver)
                    && (value == redjs::webapi::util::NULL || super::numbers::is_object(c, value))
                {
                    let destination = proxy::checked_target(c, receiver)?;
                    if !descriptors::extensible(c, destination) && parent(c, destination) != value {
                        return Ok(false);
                    }
                    super::classes::set_parent(c, destination, value)?;
                }
                return Ok(true);
            }
            ancestor = parent(c, ancestor);
        }
    }
    if matches!(c.vm.native_cell(receiver), Some(NativeCell::Closure(_))) {
        // Resolving a lazy function prototype may have created an own property.
        resolved_own(c, receiver, key)?;
        target = descriptors::write_target(c, base, key)?;
    }
    match target.mode(c, key, receiver)? {
        descriptors::Write::Store => {}
        descriptors::Write::Ignore => return Ok(true),
        descriptors::Write::Proxy => {
            return descriptors::define_on_receiver(c, receiver, key, value)
        }
        descriptors::Write::Setter(setter) => {
            return c.host_call(setter, receiver, &[value]).map(|_| true);
        }
        descriptors::Write::Blocked => return Ok(false),
    }
    base = receiver;
    let cell = c.vm.native_cell(base);
    if matches!(cell, Some(NativeCell::Array(_))) {
        if let Some(i) = index(c, key) {
            return super::keyed::set_index(c, base, i, value);
        }
        if c.layout.name_ref(&c.image, key).as_deref() == Some("length") {
            return super::keyed::set_length(c, base, value);
        }
    }
    if let Some(handle) = cell.and_then(super::typed::view_of)
        && let Some(i) = descriptors::typed_index(c, key)
    {
        super::typed::write(c, handle, i, value)?;
        return Ok(true);
    }
    if let Some(&NativeCell::Host(_, handle)) = cell
        && !c.vm.is_promise_handle(handle)
        && own_from(c, base, key, cell)?.is_none()
        && let Some(name) = c.layout.name_ref(&c.image, key)
    {
        return c.vm.host_set(handle, &name, value);
    }
    store(c, base, key, value).map(|_| true)
}

pub(super) fn store(c: &mut Calls<'_>, base: u64, key: u32, value: u64) -> Result<(), String> {
    store_with_descriptor(c, base, key, value, false)
}

pub(super) fn store_with_descriptor(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
    value: u64,
    non_default: bool,
) -> Result<(), String> {
    c.vm.native_cells.check_lifetime(base)?;
    if base == c.globals.object.bits {
        return c.globals.set(c.vm, key, value);
    }
    if let Some(NativeCell::Object(o)) = c.vm.native_cell(base)
        && let Some(slot) = super::arguments::mapped_slot(c, o, key)
        && let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(base)
    {
        o[slot] = value;
        return Ok(());
    }
    if access::store_named(c, base, key, value, non_default)? {
        return Ok(());
    }
    let has_added = c.vm.native_cells.added_keys.contains_key(&base);
    let Some(receiver) = c.vm.native_cell_mut(base) else {
        return Err(format!(
            "Unsupported AOT receiver for assignment to property {key}."
        ));
    };
    if let NativeCell::Object(o) = receiver
        && Header::kind(o[0]) == ty::REG_EXP_OBJECT
    {
        if c.layout.name(&c.image, key).as_deref() == Some("lastIndex") {
            o[3] = value;
            return Ok(());
        }
        // IsPristine permits generated reads to bypass shadowed prototype accessors.
        o[0] &= !(1 << 54);
    }
    if let NativeCell::Object(o) = receiver
        && key < 0x8000_0000
    {
        let structure = o[0] as u32;
        if let Some(index) = c.layout.slot(structure, key) {
            let added = std::mem::replace(&mut o[index], value) == 0;
            if added {
                access::record_creation(c, base, key);
            }
            return Ok(());
        }
        if !non_default
            && !has_added
            && !c.layout.guarded(structure)
            && Header::kind(o[0]) == ty::FINAL_OBJECT
            && o.len() < 64
        {
            return c.layout.store(o, key, value);
        }
    }
    if !has_added
        && let NativeCell::Object(o) = receiver
        && Header::kind(o[0]) == ty::FINAL_OBJECT
    {
        c.layout.guard_additions(o)?;
    }
    let old =
        c.vm.native_cells
            .members
            .entry(base)
            .or_default()
            .insert(key, value);
    if old.is_none() {
        access::record_creation(c, base, key);
    }
    Ok(())
}

struct DeletableField {
    slot: Slot,
    extension: bool,
    initialized: bool,
    configurable: bool,
}

pub(super) fn field_row(c: &Calls<'_>, o: &Words, key: u32) -> Result<Option<[u8; 12]>, String> {
    access::field_row(c, o, key, access::Location::Either)
}

fn deletion_field(c: &Calls<'_>, base: u64, key: u32) -> Result<Option<DeletableField>, String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell(base) else {
        return Ok(None);
    };
    if Header::kind(o[0]) != ty::COMPILED_OBJECT || key > 0xff_ffff {
        return Ok(None);
    }
    let Some(f) = field_row(c, o, key)? else {
        return Ok(None);
    };
    let extension = f[4] & 2 != 0;
    let (slot, words) = if extension {
        let Some(ext) = &o.extension else {
            return Ok(None);
        };
        let Some(slot) = Slot::in_extension(&f, ext.words[0])? else {
            return Ok(None);
        };
        (slot, &ext.words)
    } else {
        (Slot::parse(&f, o.len())?, o)
    };
    Ok((!slot.absent(words)).then_some(DeletableField {
        slot,
        extension,
        initialized: f[3] & 1 != 0,
        configurable: f[5] & 0x20 == 0,
    }))
}

pub(super) fn delete(c: &mut Calls<'_>, base: u64, key: u32, strict: bool) -> Result<bool, String> {
    if let Some(p) = proxy::of(c, base) {
        return p.delete(c, key, strict);
    }
    if matches!(c.vm.native_cell(base), Some(NativeCell::Array(_))) {
        if let Some(i) = index(c, key) {
            return super::keyed::delete_index(c, base, i, strict);
        }
        if c.layout.name(&c.image, key).as_deref() == Some("length") {
            return if strict {
                Err("Cannot delete an array's length.".into())
            } else {
                Ok(false)
            };
        }
    }
    if let Some(handle) = super::typed::view(c, base)
        && let Some(i) = descriptors::typed_index(c, key)
    {
        if i >= c.vm.typed_len(handle).unwrap_or_default() {
            return Ok(true);
        }
        return if strict {
            Err("Cannot delete a typed array element.".into())
        } else {
            Ok(false)
        };
    }
    let field = deletion_field(c, base, key)?;
    if field.is_none() && resolved_own(c, base, key)?.is_none() {
        if let Some(&NativeCell::Host(_, handle)) = c.vm.native_cell(base)
            && let Some(name) = c.layout.name(&c.image, key)
            && let Some(ok) = c.vm.host_proxy_delete(handle, &name)?
        {
            if strict && !ok {
                return Err("The host object refused property deletion.".into());
            }
            return Ok(ok);
        }
        return Ok(true);
    }
    if !descriptors::configurable(c, base, key) || field.as_ref().is_some_and(|f| !f.configurable) {
        return if strict {
            Err("Cannot delete a non-configurable AOT property.".into())
        } else {
            Ok(false)
        };
    }
    super::arguments::detach(c, base, key, None);
    if base == c.globals.object.bits {
        c.globals.remove(key);
    } else if let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(base) {
        if let Some(field) = field {
            c.layout.guard_stores(o)?;
            if field.extension {
                field.slot.clear(&mut o.extension.as_mut().unwrap().words)?;
            } else {
                field.slot.clear(o)?;
            }
            if field.initialized {
                o[1] &= !(u64::from(SHAPE_MARK) << 32);
            }
        } else if let Some(i) = c.layout.slot(o[0] as u32, key) {
            c.layout.guard_stores(o)?;
            o[i] = 0;
        }
    }
    if let Some(map) = c.vm.native_cells.members.get_mut(&base) {
        map.remove(&key);
    }
    if let Some(keys) = c.vm.native_cells.added_keys.get_mut(&base) {
        keys.retain(|&id| id != key);
        c.vm.native_store(base);
    }
    if let Some(map) = c.vm.native_cells.descriptors.get_mut(&base) {
        map.remove(&key);
    }
    if let Some(map) = c.vm.native_cells.accessors.get_mut(&base) {
        map.remove(&key);
    }
    Ok(true)
}

#[skathi_macros::aot_fn]
unsafe fn get_by_id(instance: InstancePtr, base: u64, key: u32) -> OperationResult {
    // SAFETY: the receiver is looked up only in this instance's registry.
    let c = unsafe { calls(instance) };
    let value = get(c, base, key)
        .map(|v| v.unwrap_or(UNDEF))
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn get_cached(instance: InstancePtr, base: u64, key: u32, _frame: u32) -> OperationResult {
    // SAFETY: caching is optional, the receiver and key use the same ABI.
    unsafe { get_by_id(instance, base, key) }
}

#[skathi_macros::aot_fn]
unsafe fn has_own(instance: InstancePtr, base: u64, key: u32) -> OperationResult {
    // SAFETY: the receiver is looked up only in this instance's registry.
    let c = unsafe { calls(instance) };
    let value = super::boxed::object(c, base)
        .and_then(|base| descriptors::own(c, base, key))
        .map(|v| u64::from(v.is_some()))
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn in_by_id(instance: InstancePtr, base: u64, key: u32) -> OperationResult {
    // SAFETY: the receiver is looked up only in this instance's registry.
    let c = unsafe { calls(instance) };
    let value = if super::numbers::is_object(c, base) {
        has(c, base, key)
    } else {
        Err("The right-hand side of in must be an object.".into())
    }
    .map(u64::from)
    .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}
#[skathi_macros::aot_fn]
unsafe fn put_by_id<const MODE: u32>(
    instance: InstancePtr,
    base: u64,
    key: u32,
    value: u64,
) -> u64 {
    // SAFETY: the stub has stopped the mutator, and the VM remembers the owner.
    let c = unsafe { calls(instance) };
    let result = if MODE == 2 {
        descriptors::define_field(c, base, key, value)
    } else {
        assign(c, base, key, value, MODE == 0)
    };
    if let Err(e) = result {
        c.fail(e);
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn delete_by_id<const STRICT: bool>(
    instance: InstancePtr,
    base: u64,
    key: u32,
) -> OperationResult {
    // SAFETY: the stub operates on this VM's named properties only.
    let c = unsafe { calls(instance) };
    let value = delete(c, base, key, STRICT)
        .map(u64::from)
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe fn uid_key(c: &mut Calls<'_>, uid: *const u8) -> Result<u32, String> {
    // SymbolImpl immediately follows the four-word symbol prefix. Two symbols
    // with identical descriptions must keep distinct keys.
    if let Some(base) = (uid as u64).checked_sub(32)
        && let Some(NativeCell::Symbol(o)) = c.vm.native_cell(base)
        && o[1] == uid as u64
    {
        return Ok(o[9] as u32);
    }
    // SAFETY: name stubs keep the underlying identifier alive during this call.
    let name = unsafe { uid_text(uid) }?;
    c.layout.intern(&c.image, &name)
}

unsafe fn uid_text(uid: *const u8) -> Result<String, String> {
    if uid.is_null() || !(uid as usize).is_multiple_of(8) {
        return Err("Invalid AOT property identifier.".into());
    }
    // SAFETY: DeleteByName supplies a rooted UniquedStringImpl. Its length,
    // character pointer and flags occupy offsets 4, 8 and 16 in the x64 ABI.
    let (length, data, flags) = unsafe {
        (
            uid.add(4).cast::<u32>().read() as usize,
            uid.add(8).cast::<*const u8>().read(),
            uid.add(16).cast::<u32>().read(),
        )
    };
    if flags & 0x20 != 0
        || data.is_null()
        || length > i32::MAX as usize
        || flags & 4 == 0 && !(data as usize).is_multiple_of(2)
    {
        return Err("Unknown AOT string or symbol identifier.".into());
    }
    let name = if flags & 4 != 0 {
        // SAFETY: the string owns length contiguous Latin-1 code units.
        unsafe { std::slice::from_raw_parts(data, length) }
            .iter()
            .copied()
            .map(char::from)
            .collect()
    } else {
        // SAFETY: the string owns length contiguous UTF-16 code units.
        let units = unsafe { std::slice::from_raw_parts(data.cast::<u16>(), length) };
        String::from_utf16(units).map_err(|_| "Unpaired surrogate in an AOT property name.")?
    };
    Ok(name)
}

#[skathi_macros::aot_fn]
unsafe fn delete_by_name<const STRICT: bool>(
    instance: InstancePtr,
    base: u64,
    uid: *const u8,
) -> OperationResult {
    // SAFETY: the suspended stub keeps the receiver and its property UID alive.
    let c = unsafe { calls(instance) };
    let value = unsafe { uid_key(c, uid) }
        .and_then(|key| delete(c, base, key, STRICT))
        .map(u64::from)
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn put_cached(
    instance: InstancePtr,
    base: u64,
    value: u64,
    key: u32,
    _cache: usize,
    mode: u32,
) -> u64 {
    // SAFETY: the receiver, key and value follow the uncached operation ABI.
    unsafe {
        match mode {
            1 => put_by_id::<1>(instance, base, key, value),
            2 => put_by_id::<2>(instance, base, key, value),
            _ => put_by_id::<0>(instance, base, key, value),
        }
    }
}

#[skathi_macros::aot_fn]
unsafe fn define_field(instance: InstancePtr, base: u64, property: u64, value: u64) -> u64 {
    // SAFETY: the executing frame roots the receiver, key and value until return.
    let c = unsafe { calls(instance) };
    if let Err(e) = descriptors::property_key(c, property)
        .and_then(|key| descriptors::define_field(c, base, key, value))
    {
        c.fail(e);
    }
    0
}

fn created_field_name(fields: &[u8], slot_key: u32) -> Option<u32> {
    const OUT_OF_LINE_SLOT: u32 = 1 << 15;
    if slot_key == 0 || slot_key > u32::from(u16::MAX) {
        return None;
    }
    let offset = slot_key & !OUT_OF_LINE_SLOT;
    let outside = slot_key & OUT_OF_LINE_SLOT != 0;
    fields
        .chunks_exact(12)
        .find(|f| (f[4] & 2 != 0) == outside && word(f, 8) & 0xff_ffff == offset)
        .map(|f| word(f, 0) & 0xff_ffff)
}

#[skathi_macros::aot_fn]
unsafe fn created<const BY_OFFSET: bool>(instance: InstancePtr, base: u64, requested: u32) {
    // SAFETY: the stub has completed a field write on the suspended image frame.
    let c = unsafe { calls(instance) };
    let key = if BY_OFFSET {
        let Some(NativeCell::Object(o)) = c.vm.native_cell(base) else {
            c.fail("An AOT field creation requires a record.".into());
            return;
        };
        let Some(name) = fields(&c.image, shape(o))
            .ok()
            .and_then(|items| created_field_name(items, requested))
        else {
            c.fail(format!("Unsupported AOT field location {requested}."));
            return;
        };
        name
    } else {
        requested
    };
    access::record_creation(c, base, key);
    c.vm.native_store(base);
}

#[skathi_macros::aot_fn]
unsafe fn try_finish_birth(instance: InstancePtr, base: u64) {
    // SAFETY: the allocating image has returned from its constructor, keeping the cell live.
    let c = unsafe { calls(instance) };
    finish_birth(c, base);
}

fn finish_birth(c: &mut Calls<'_>, base: u64) {
    let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(base) else {
        return;
    };
    // Shape bit 23 is clear until initialization completes. Keep the checked
    // paths for properties outside their original slots and for frozen records.
    let unmarked = u64::from(SHAPE_MARK) << 32;
    if Header::kind(o[0]) != ty::COMPILED_OBJECT || o[1] & (unmarked | 0x3800_0000) != 0 {
        return;
    }
    let Ok(items) = fields(&c.image, shape(o)) else {
        return;
    };
    for field in items.chunks_exact(12).filter(|f| f[3] & 3 != 0) {
        let Ok(slot) = Slot::parse(field, o.len()) else {
            return;
        };
        if slot.absent(o)
            || field[3] & 2 != 0
                && !matches!(slot.read(o), Ok(Some(v)) if v != UNDEF && v != redjs::webapi::util::NULL)
        {
            return;
        }
    }
    o[1] |= unmarked;
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    access::install(slots);
    lookup::install(slots);
    leaf::install(slots);
    slots[op::ENSURE_EXTENSION_GRANULES] = extension::ensure as *const ();
    slots[op::ENSURE_EXTENSION_GRANULES_WITHOUT_COLLECTING] = extension::ensure as *const ();
    slots[op::TRY_FINISH_BIRTH] = try_finish_birth as *const ();
    slots[op::VIRTUAL_CALL_TRAMPOLINE] = super::host::virtual_call as *const ();
    slots[op::IS_CONSTRUCTOR] = proxy::is_constructor as *const ();
    slots[op::DID_CREATE_FIELD] = created::<false> as *const ();
    slots[op::DID_CREATE_FIELD_AT] = created::<true> as *const ();
    descriptors::install(slots);
    slots[op::DEFINE_BY_ID] = put_by_id::<2> as *const ();
    slots[op::DEFINE_FIELD] = define_field as *const ();
    slots[op::ALLOCATE_SLOW] = allocate_slow as *const ();
    slots[op::ALLOCATE_SLOW_FROM_TEMPLATE] = allocate_template as *const ();
    slots[op::GET_HEADER_OF_ALLOCATION] = allocation_header as *const ();
    slots[op::NEW_DICTIONARY] = dictionary as *const ();
    slots[op::GET_BY_ID] = get_by_id as *const ();
    slots[op::PUT_BY_ID] = put_by_id::<0> as *const ();
    slots[op::PUT_BY_ID_SLOPPY] = put_by_id::<1> as *const ();
    slots[op::DELETE_BY_ID] = delete_by_id::<true> as *const ();
    slots[op::DELETE_BY_ID_SLOPPY] = delete_by_id::<false> as *const ();
    slots[op::DELETE_BY_NAME] = delete_by_name::<true> as *const ();
    slots[op::DELETE_BY_NAME_SLOPPY] = delete_by_name::<false> as *const ();
    slots[op::IN_BY_ID_AND_CACHE] = in_by_id as *const ();
    slots[op::HAS_OWN_BY_ID_AND_CACHE] = has_own as *const ();
    slots[op::GET_BY_ID_AND_CACHE] = get_cached as *const ();
    slots[op::PUT_BY_ID_AND_CACHE] = put_cached as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::tests::fixture;
    use crate::aot::Value;

    #[test]
    fn replacing_an_earlier_dynamic_property_restarts_a_partial_scan() {
        let mut vm = crate::Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
        let owner = vm
            .alloc_native(NativeCell::array_with_length(0).unwrap())
            .unwrap();
        let child = vm.alloc_image_cell(NativeCell::string("last")).unwrap();
        let members = vm.native_cells.members.entry(owner.bits).or_default();
        for key in 0..8192 {
            members.insert(key, child);
        }
        vm.pause_native_scan(owner.bits);
        let first = vm.alloc_image_cell(NativeCell::string("first")).unwrap();
        vm.native_cells
            .members
            .get_mut(&owner.bits)
            .unwrap()
            .insert(0, first);
        vm.native_store(owner.bits);
        vm.finish_native_scan();
        assert!(vm.native_cell(first).is_some());
        assert!(vm.native_cell(child).is_some());
    }

    #[test]
    fn environment_traces_both_narrow_captures_after_the_header() {
        let mut record = [0u8; 48];
        record[0] = ENVIRONMENT;
        record[24..28].copy_from_slice(&28u32.to_le_bytes());
        record[36..40].copy_from_slice(&2u32.to_le_bytes());
        record[40..44].copy_from_slice(&8u32.to_le_bytes());
        record[44..48].copy_from_slice(&12u32.to_le_bytes());
        let allocation = Allocation {
            header: Header::environment(1),
            constructed: false,
            order_and_shape: 0,
            len: 2,
            kind: ENVIRONMENT,
            narrow: Allocation::narrow_fields(&record, &record, 2).unwrap(),
            empty_slots: vec![],
        };
        let mut vm = crate::Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
        let captures =
            ["left", "right"].map(|s| vm.alloc_image_cell(NativeCell::string(s)).unwrap());
        let body = captures.map(|bits| encode_cell(bits).unwrap().to_le_bytes());
        let cell = allocation.cell(Some(body.as_flattened())).unwrap();
        let environment = vm.alloc_native(cell).unwrap();
        vm.collect(true);
        assert!(captures.iter().all(|&bits| vm.native_cell(bits).is_some()));
        drop(environment);
        vm.collect(true);
        assert!(captures.iter().all(|&bits| vm.native_cell(bits).is_none()));
    }

    #[test]
    fn creation_distinguishes_inline_and_extension_slots_at_the_same_offset() {
        let fields = [
            1, 0, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 16, 0, 0, 0,
        ];
        assert_eq!(created_field_name(&fields, 16), Some(1));
        assert_eq!(created_field_name(&fields, 0x8010), Some(2));
        assert_eq!(created_field_name(&fields, 0x8018), None);
        assert_eq!(created_field_name(&fields, 0x1_0010), None);
    }

    #[test]
    fn property_uid_reads_latin1_and_wide_names() {
        for name in ["éÿ", "имя 🦀", "a\0b"] {
            let s = crate::aot::string::FlatString::new(Header::string(), name);
            // SAFETY: the string owns the implementation and the character buffer.
            let text = unsafe { uid_text(s.implementation() as *const u8) }.unwrap();
            assert_eq!(text, name);
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn delete_by_name_keeps_symbol_identity() {
        fixture(
            r#"(o:Record<symbol,unknown>) {
            const a = Symbol("same"), b = Symbol("same");
            o[a] = 1;
            o[b] = 2;
            return delete o[a] && !(a in o) && o[b] === 2;
        }"#,
            |m, f| {
                assert!(m.image.uses(op::DELETE_BY_NAME));
                let object = m.object(&[]).unwrap();
                // SAFETY: the module's two symbol keys remain live through the deletion.
                let result = unsafe { m.call(f, &[object]) }.unwrap();
                assert_eq!(result.as_bool(), Some(true));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn delete_and_reinsert_compiled_property() {
        fixture(
            "(value:unknown,key:string) {
            const o:Record<string,unknown> = {x:value,y:2};
            if (!delete o[key] || key in o || o.y !== 2) return false;
            o[key] = value;
            return o[key] === value && o.y === 2;
        }",
            |m, f| {
                let value = m.string("kept").unwrap();
                let key = m.string("x").unwrap();
                // SAFETY: the compiled record has ordinary boxed fields.
                let result = unsafe { m.call(f, &[value, key]) }.unwrap();
                assert_eq!(result.as_bool(), Some(true));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn image_allocates_and_reads_its_own_object() {
        let source = "(o:{x:unknown,y:unknown}|null,x:unknown,y:unknown) {
            if (o===null) return {y,x}; return o.x;
        }";
        fixture(source, |m, f| {
            let x = m.string("retained").unwrap();
            let child = x.bits;
            // SAFETY: this entry allocates one record of two boxed slots then reads one by shape.
            let record = unsafe { m.call(f, &[Value::NULL, x, Value::number(42.)]) }.unwrap();
            m.collect(true);
            assert!(m.vm.native_cell(child).is_some());
            let Some(NativeCell::Object(o)) = m.vm.native_cell(record.bits) else {
                panic!()
            };
            assert_eq!((o[0] >> 40) as u8, 97);
            assert_ne!(shape(o), 0);
            assert_eq!((o[1] as u32) >> 15, 2);
            // SAFETY: record and entry are from the same image and the branch reads o.x.
            let read = unsafe { m.call(f, &[record, Value::UNDEFINED, Value::UNDEFINED]) }.unwrap();
            assert_eq!(m.text(&read).unwrap(), "retained");
            drop(read);
            m.collect(true);
            assert!(m.vm.native_cell(child).is_none());
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn compiled_record_keeps_its_inline_storage_when_properties_are_added() {
        let source = "(o:Record<string,unknown>|null, value:unknown) {
            if (o===null) return {first:value, second:value};
            if (value===undefined) return o.extra0;
            for (let i=0; i<16; i++) o['extra'+i]=value;
            return o;
        }";
        fixture(source, |m, f| {
            // SAFETY: this branch allocates a record with two boxed fields.
            let record = unsafe { m.call(f, &[Value::NULL, Value::number(1.)]) }.unwrap();
            let Some(NativeCell::Object(o)) = m.vm.native_cell(record.bits) else {
                panic!()
            };
            assert_eq!(Header::kind(o[0]), ty::COMPILED_OBJECT);
            assert!(o.bytes() < 2 * size_of_val(&o[..]));
            let len = o.len();
            let value = m.string("kept").unwrap();
            // SAFETY: the image extends its own rooted record.
            let result = unsafe { m.call(f, &[record.clone(), value]) }.unwrap();
            assert_eq!(result.bits, record.bits);
            m.collect(true);
            let Some(NativeCell::Object(o)) = m.vm.native_cell(record.bits) else {
                panic!()
            };
            assert_eq!((o.address(), o.len()), (record.bits, len));
            // SAFETY: the read uses the same record after collection.
            let first = unsafe { m.call(f, &[record, Value::UNDEFINED]) }.unwrap();
            assert_eq!(m.text(&first).unwrap(), "kept");
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn optional_fields_keep_their_keys_in_extension_storage() {
        fixture(
            "(x:number,v:unknown) {
            const o:Record<string,unknown> = {first:v};
            if (x === 0) o.k0 = v;
            if (x === 1) o.k1 = v;
            if (x === 2) o.k2 = v;
            return Object.keys(o).join();
        }",
            |m, f| {
                assert!(m.image.uses(op::DID_CREATE_FIELD_AT));
                assert!(m.image.uses(op::ENSURE_EXTENSION_GRANULES));
                for i in [1, 0, 2] {
                    let value = m.string("kept").unwrap();
                    // SAFETY: the image creates a fresh record from the two rooted arguments.
                    let result = unsafe { m.call(f, &[Value::number(i as f64), value]) }.unwrap();
                    assert_eq!(m.text(&result).unwrap(), format!("first,k{i}"));
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn adding_an_inline_property_updates_the_active_instance() {
        fixture("(o:{x?:unknown},v:unknown) {o.x=v;return o.x;}", |m, f| {
            let obj = m.object(&[]).unwrap();
            let other = m.object(&[]).unwrap();
            let key = m.layout.key(&m.image, "x").unwrap();
            m.collect(true);
            for i in 0..80 {
                let value = m.string(&format!("v{i}")).unwrap();
                let ptr = value.bits;
                // SAFETY: the receiver is extensible and all stores use boxed slots.
                let read = unsafe { m.call(f, &[obj.clone(), value]) }.unwrap();
                assert_eq!(read.bits, ptr);
                drop(read);
                m.collect(false);
                assert!(m.vm.native_cell(ptr).is_some());
            }
            let Some(NativeCell::Object(o)) = m.vm.native_cell(other.bits) else {
                panic!()
            };
            assert_eq!(m.layout.slot(o[0] as u32, key), None);
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn mutable_environment_traces_the_first_variable() {
        let source = "(v:unknown){
            let item=v; return function swap(x:unknown) { const prev=item; item=x; return prev; };
        }";
        fixture(source, |m, f| {
            let initial = m.string("initial").unwrap();
            // SAFETY: the closure captures an environment with a single boxed variable.
            let swap = unsafe { m.call(f, &[initial]) }.unwrap();
            m.collect(true);
            for (prev, new) in [("initial", "next"), ("next", "last")] {
                let input = m.string(new).unwrap();
                // SAFETY: swap uses the environment from this image and the normal write barrier.
                let read = unsafe { m.call(&swap, &[input]) }.unwrap();
                assert_eq!(m.text(&read).unwrap(), prev);
                m.collect(false);
            }
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn full_closure_property_and_capture_are_both_traced() {
        let source = "(x:unknown, y:unknown) {
            function read(){return x;} read.value=y; return read;
        }";
        fixture(source, |m, f| {
            let x = m.string("captured").unwrap();
            let y = m.string("property").unwrap();
            let ptr = y.bits;
            // SAFETY: this factory requests a full closure and stores a boxed property.
            let read = unsafe { m.call(f, &[x, y]) }.unwrap();
            m.collect(true);
            assert!(m.vm.native_cell(ptr).is_some());
            // SAFETY: the returned function loads the first full-closure capture.
            let result = unsafe { m.call(&read, &[]) }.unwrap();
            assert_eq!(m.text(&result).unwrap(), "captured");
            drop(read);
            m.collect(true);
            assert!(m.vm.native_cell(ptr).is_none());
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn late_closure_captures_are_initialized_by_the_image() {
        let source = "(a:number,b:number,c:number,d:number){
            const e=a+b;return function get(){return a+b+c+d+e;}
        }";
        fixture(source, |m, f| {
            // SAFETY: the image stores its fifth boxed capture just after the allocation stub.
            let get = unsafe { m.call(f, &[1., 2., 3., 4.].map(Value::number)) }.unwrap();
            m.collect(true);
            // SAFETY: all five captures are boxed numbers in this VM.
            assert_eq!(unsafe { m.call(&get, &[]) }.unwrap().as_number(), Some(13.));
        });
    }
}
