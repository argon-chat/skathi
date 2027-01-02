use super::{
    calls, descriptors, extension, fields, layout, own, parent, proxy, shape, word, Calls, Closure,
    Header, Image, InstancePtr, NativeCell, Slot, Words, ENTRY_COUNT, SHAPE_MARK, UNDEF,
};
use crate::aot::{
    abi::{op, slot_kind, ty},
    closure::ClosureInfo,
};
use redjs::webapi::util::NULL;

#[cfg(test)]
mod tests;

const INVALID: &str = "Invalid AOT compiled field slot.";
const INVALID_RECEIVER: &str = "This field operation requires a compiled AOT object.";
const FIELD_SIZE: usize = 12;
const NAME_MASK: u32 = 0xff_ffff;
const FILLED_AT_BIRTH: u8 = 1;
const RAW_AT_BIRTH: u8 = 1 << 1;
const HELD_FILLED: u8 = 1 << 5;
const OUT_OF_LINE: u8 = 1 << 1;
const LIBRARY_ACCESSORS: u8 = 1 << 2;
const MAY_EXIST_WITHOUT_STORAGE: u8 = 1 << 4;
const CAPTURES_OBJECT: u8 = 1 << 5;
const PRIVATE: u8 = 1 << 6;
const BRAND: u8 = 1 << 7;
const CAPTURES_ENVIRONMENT: u8 = 1;
const ACCESSOR: u8 = 1 << 6;
const ATTRIBUTES: u8 = 0x78;
const SLOT_OUT_OF_LINE: u8 = 1;
pub(super) const FIELD_OUTSIDE_SLOT: u64 = 1 << 27;
const HAS_EXTRA_PROPERTIES: u64 = 1 << 28;
const UNMARKED: u64 = (SHAPE_MARK as u64) << 32;

fn object<'a>(c: &'a Calls<'_>, base: u64) -> Result<&'a Words, String> {
    match c.vm.native_cell(base) {
        Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::COMPILED_OBJECT => Ok(o),
        _ => Err(INVALID_RECEIVER.into()),
    }
}

pub(super) fn extra(c: &Calls<'_>, base: u64, key: u32) -> Option<u64> {
    c.vm.native_cells.members.get(&base)?.get(&key).copied()
}

pub(super) fn record_creation(c: &mut Calls<'_>, base: u64, key: u32) {
    if let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(base)
        && Header::kind(o[0]) == ty::COMPILED_OBJECT
    {
        // The image's fast enumeration path only sees its static key order.
        o[1] |= HAS_EXTRA_PROPERTIES;
        if c.vm
            .native_cells
            .added_keys
            .get(&base)
            .is_some_and(|keys| keys.contains(&key))
        {
            return;
        }
    }
    c.vm.native_cells
        .added_keys
        .entry(base)
        .or_default()
        .push(key);
}

const FIELD_CACHE_SIZE: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Location {
    Either,
    Inline,
    Extension,
}

#[derive(Clone, Copy)]
struct CachedField {
    shape: u32,
    key: u32,
    location: Location,
    field: Option<Field>,
}

pub(in crate::aot::entry) struct FieldCache(
    Box<[std::cell::Cell<Option<CachedField>>; FIELD_CACHE_SIZE]>,
);

impl Default for FieldCache {
    fn default() -> Self {
        Self(Box::new(std::array::from_fn(|_| {
            std::cell::Cell::new(None)
        })))
    }
}

#[derive(Clone, Copy)]
struct Field {
    row: [u8; FIELD_SIZE],
    index: usize,
}

impl Field {
    fn find(
        image: &Image<'_>,
        o: &Words,
        test: impl Fn(&[u8]) -> bool,
    ) -> Result<Option<Self>, String> {
        let rows = fields(image, shape(o))?;
        Ok(rows
            .as_chunks::<FIELD_SIZE>()
            .0
            .iter()
            .enumerate()
            .find(|(_, row)| test(&row[..]))
            .map(|(index, &row)| Self { row, index }))
    }

    fn named(c: &Calls<'_>, o: &Words, key: u32) -> Result<Option<Self>, String> {
        Self::lookup(c, o, key, Location::Either)
    }

    fn lookup(
        c: &Calls<'_>,
        o: &Words,
        key: u32,
        location: Location,
    ) -> Result<Option<Self>, String> {
        if key == 0 || key > NAME_MASK {
            return Ok(None);
        }
        let shape = shape(o);
        let hash = shape.wrapping_mul(31) ^ key ^ (location as u32 * 43);
        let entry = &c.constants.fields.0[hash as usize % FIELD_CACHE_SIZE];
        if let Some(hit) = entry.get()
            && hit.shape == shape
            && hit.key == key
            && hit.location == location
        {
            return Ok(hit.field);
        }
        let field = Self::find(&c.image, o, |row| {
            row[4] & PRIVATE == 0
                && word(row, 0) & NAME_MASK == key
                && match location {
                    Location::Either => true,
                    Location::Inline => row[4] & OUT_OF_LINE == 0,
                    Location::Extension => row[4] & OUT_OF_LINE != 0,
                }
        })?;
        // Only the image record is immutable. Storage and presence belong to each receiver.
        entry.set(Some(CachedField {
            shape,
            key,
            location,
            field,
        }));
        Ok(field)
    }

    fn from_stub(c: &Calls<'_>, base: u64, header: u64, payload: u64) -> Result<Self, String> {
        let kind = (header >> 32) as u8;
        if !matches!(
            kind,
            slot_kind::FIELD
                | slot_kind::FIELD_GETTER
                | slot_kind::FIELD_CREATION
                | slot_kind::FIELD_OR_INHERITED
                | slot_kind::FIELD_OR_INHERITED_ACCESSOR
                | slot_kind::FIELD_OR_INHERITED_FIELD
                | slot_kind::VARIABLE
        ) {
            return Err(INVALID.into());
        }
        let outside = (header >> 40) as u8 & SLOT_OUT_OF_LINE != 0;
        Self::find(&c.image, object(c, base)?, |row| {
            word(row, 8) == payload as u32 && (row[4] & OUT_OF_LINE != 0) == outside
        })?
        .ok_or_else(|| INVALID.into())
    }

    fn name(&self) -> u32 {
        word(&self.row, 0) & NAME_MASK
    }
    fn out_of_line(&self) -> bool {
        self.row[4] & OUT_OF_LINE != 0
    }

    fn slot(&self, o: &Words) -> Result<Option<Slot>, String> {
        if self.out_of_line() {
            let bits = o.extension.as_ref().map_or(0, |e| e.words[0]);
            Slot::in_extension(&self.row, bits)
        } else {
            Slot::parse(&self.row, o.len()).map(Some)
        }
    }

    fn storage<'a>(&self, o: &'a Words) -> Result<&'a [u64], String> {
        if self.out_of_line() {
            Ok(&o.extension.as_ref().ok_or(INVALID)?.words)
        } else {
            Ok(o)
        }
    }

    fn listed(&self, c: &Calls<'_>, base: u64) -> Result<bool, String> {
        let key = self.name();
        if c.vm
            .native_cells
            .added_keys
            .get(&base)
            .is_some_and(|keys| keys.contains(&key))
        {
            return Ok(true);
        }
        Ok(super::super::enumeration::record_keys(c, object(c, base)?)?.contains(&key))
    }

    fn present(&self, c: &Calls<'_>, base: u64) -> Result<bool, String> {
        let o = object(c, base)?;
        let Some(slot) = self.slot(o)? else {
            return Ok(false);
        };
        let words = self.storage(o)?;
        if slot.needs_key_order(words) {
            return self.listed(c, base);
        }
        Ok(!slot.absent(words))
    }

    fn read(&self, c: &mut Calls<'_>, base: u64) -> Result<u64, String> {
        let o = object(c, base)?;
        let Some(slot) = self.slot(o)? else {
            return Ok(UNDEF);
        };
        let words = self.storage(o)?;
        if slot.needs_key_order(words) && !self.listed(c, base)? {
            return Ok(UNDEF);
        }
        if slot.needs_closure(words) {
            return self.materialize(c, base, slot);
        }
        Ok(slot.read(words)?.unwrap_or(UNDEF))
    }

    fn materialize(&self, c: &mut Calls<'_>, base: u64, slot: Slot) -> Result<u64, String> {
        if self.out_of_line() {
            return Err(INVALID.into());
        }
        let o = object(c, base)?;
        let record = layout(&c.image, shape(o))?;
        let counts = word(record, 16);
        let start = 32 + FIELD_SIZE * (counts as u16 as usize);
        let end = start + 4 * (counts >> 16) as usize;
        let operands = record
            .get(start..end)
            .ok_or(INVALID)?
            .chunks_exact(12)
            .find(|entry| word(entry, 0) as usize == self.index)
            .ok_or("Missing AOT deferred closure metadata.")?;
        let number = word(operands, 4);
        let capture = if self.row[4] & CAPTURES_OBJECT != 0 {
            Some(base)
        } else if self.row[5] & CAPTURES_ENVIRONMENT != 0 {
            Some(Slot::environment(word(operands, 8), o)?)
        } else {
            None
        };
        if let Some(value) = capture
            && c.vm.native_cell(value).is_none()
        {
            return Err("Missing AOT deferred closure capture.".into());
        }
        let info = ClosureInfo::read(&c.image, number)?;
        let closure = Closure::new(info, capture.as_slice())?;
        let mut held = c.vm.alloc_native(NativeCell::Closure(closure))?;
        if self.row[5] & ACCESSOR != 0 {
            let mut pair = Words::new(3);
            pair[0] = Header::getter_setter().bits();
            pair[1] = held.bits;
            held = c.vm.alloc_native(NativeCell::Object(pair))?;
        }
        let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(base) else {
            return Err(INVALID_RECEIVER.into());
        };
        slot.write(o, held.bits)?;
        Ok(held.bits)
    }

    fn write(
        &self,
        c: &mut Calls<'_>,
        base: u64,
        value: u64,
        create: bool,
        non_default: bool,
    ) -> Result<(), String> {
        let key = self.name();
        let was_present = self.present(c, base)?;
        if !was_present && !create {
            return Err("Expected an initialized AOT property.".into());
        }
        let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(base) else {
            return Err(INVALID_RECEIVER.into());
        };
        if self.out_of_line() && self.slot(o)?.is_none() {
            let offset = word(&self.row, 8) & NAME_MASK;
            if !(8..520).contains(&offset) {
                return Err(INVALID.into());
            }
            extension::grow(&c.image, o, 1u64 << (offset / 8 - 1))?;
        }
        let slot = self.slot(o)?.ok_or(INVALID)?;
        let words = if self.out_of_line() {
            &mut o.extension.as_mut().ok_or(INVALID)?.words
        } else {
            &mut *o
        };
        let change_attributes = !was_present && self.row[5] & ATTRIBUTES != 0;
        if non_default || change_attributes || slot.write(words, value).is_err() {
            // Direct reads and writes to a populated slot bypass dynamic descriptors.
            slot.clear(words)?;
            c.layout.guard_stores(o)?;
            o[1] = (o[1] | FIELD_OUTSIDE_SLOT | HAS_EXTRA_PROPERTIES) & !UNMARKED;
            c.vm.native_cells
                .members
                .entry(base)
                .or_default()
                .insert(key, value);
            if change_attributes {
                c.vm.native_cells
                    .descriptors
                    .entry(base)
                    .or_default()
                    .insert(key, 7);
            }
        } else if self.row[3] & RAW_AT_BIRTH != 0 && matches!(value, UNDEF | NULL) {
            o[1] &= !UNMARKED;
        }
        if !was_present {
            record_creation(c, base, key);
            if self.row[3] & FILLED_AT_BIRTH != 0 {
                super::finish_birth(c, base);
            }
        }
        Ok(())
    }
}

pub(super) fn field_row(
    c: &Calls<'_>,
    o: &Words,
    key: u32,
    location: Location,
) -> Result<Option<[u8; FIELD_SIZE]>, String> {
    Ok(Field::lookup(c, o, key, location)?.map(|field| field.row))
}

pub(in crate::aot::entry) fn boxed_offset(c: &Calls<'_>, o: &Words, key: u32) -> Option<u32> {
    if Header::kind(o[0]) != ty::COMPILED_OBJECT || o[1] & FIELD_OUTSIDE_SLOT != 0 {
        return None;
    }
    let field = Field::lookup(c, o, key, Location::Inline).ok()??;
    if field.row[4] & (BRAND | LIBRARY_ACCESSORS | MAY_EXIST_WITHOUT_STORAGE) != 0
        || field.row[5] & ACCESSOR != 0
    {
        return None;
    }
    let index = field.slot(o).ok()??.boxed_word()?;
    (o[index] != 0).then_some((index * 8) as u32)
}

pub(in crate::aot::entry) fn resolved_own(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
) -> Result<Option<u64>, String> {
    if let Some(handle) = super::super::typed::view(c, base)
        && let Some(index) = descriptors::typed_index(c, key)
    {
        return super::super::typed::read(c, handle, index);
    }
    resolved_named(c, base, key, own(c, base, key))
}

pub(super) fn resolved_named(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
    result: Result<Option<u64>, String>,
) -> Result<Option<u64>, String> {
    if matches!(result, Ok(None))
        && matches!(c.vm.native_cell(base), Some(NativeCell::Closure(_)))
        && c.layout.lookup(&c.image, "prototype") == Some(key)
        && proxy::constructible(c, base)
    {
        return super::super::classes::init_prototype(c, base, key, descriptors::WRITABLE)
            .map(Some);
    }
    if result.is_err()
        && let Ok(o) = object(c, base)
        && let Some(field) = Field::named(c, o, key)?
        && !field.out_of_line()
        && let Some(slot) = field.slot(o)?
        && slot.needs_closure(o)
    {
        return field.materialize(c, base, slot).map(Some);
    }
    result
}

pub(super) fn store_named(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
    value: u64,
    non_default: bool,
) -> Result<bool, String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell(base) else {
        return Ok(false);
    };
    if Header::kind(o[0]) != ty::COMPILED_OBJECT {
        return Ok(false);
    }
    let field = Field::named(c, o, key)?;
    if let Some(entry) =
        c.vm.native_cells
            .members
            .get_mut(&base)
            .and_then(|m| m.get_mut(&key))
    {
        *entry = value;
        c.vm.native_store(base);
        return Ok(true);
    }
    let Some(field) = field else {
        return Ok(false);
    };
    field.write(c, base, value, true, non_default)?;
    Ok(true)
}

fn held_filled(c: &Calls<'_>, base: u64) -> Result<bool, String> {
    let o = object(c, base)?;
    for (index, &row) in fields(&c.image, shape(o))?
        .as_chunks::<FIELD_SIZE>()
        .0
        .iter()
        .enumerate()
    {
        if row[3] & HELD_FILLED != 0 && !(Field { row, index }).present(c, base)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn stores_pass(c: &Calls<'_>, base: u64) -> Result<bool, String> {
    let o = object(c, base)?;
    if o[1] & (HAS_EXTRA_PROPERTIES | FIELD_OUTSIDE_SLOT) != 0
        || !descriptors::extensible(c, base)
        || c.vm.native_cells.members.contains_key(&base)
        || c.vm.native_cells.prototypes.values().any(|&v| v == base)
    {
        return Ok(false);
    }
    for row in fields(&c.image, shape(o))?.chunks_exact(FIELD_SIZE) {
        if row[4] & (PRIVATE | BRAND) != 0 {
            continue;
        }
        let key = word(row, 0) & NAME_MASK;
        if key == 0 || c.layout.name(&c.image, key).as_deref() == Some("__proto__") {
            return Ok(false);
        }
        let mut proto = parent(c, base);
        for depth in 0..256 {
            if proto == NULL {
                break;
            }
            if depth == 255
                || proxy::of(c, proto).is_some()
                || !matches!(c.vm.native_cell(proto), Some(NativeCell::Object(_)))
            {
                return Ok(false);
            }
            match own(c, proto, key) {
                Ok(None) => proto = parent(c, proto),
                Ok(Some(_)) => {
                    if !matches!(
                        descriptors::write_mode(c, proto, key),
                        Ok(descriptors::Write::Store)
                    ) {
                        return Ok(false);
                    }
                    break;
                }
                Err(_) => return Ok(false),
            }
        }
    }
    Ok(true)
}

#[skathi_macros::aot_fn]
unsafe fn probe<const OP: usize>(p: InstancePtr, base: u64) -> usize {
    // SAFETY: the stub retains the compiled object until this non-allocating test returns.
    let c = unsafe { calls(p) };
    let result = if OP == op::ARE_HELD_FIELDS_FILLED {
        held_filled(c, base)
    } else {
        stores_pass(c, base)
    };
    result
        .map(usize::from)
        .unwrap_or_else(|e| c.fail(e) as usize)
}

#[skathi_macros::aot_fn]
unsafe fn read(p: InstancePtr, base: u64, header: u64, payload: u64, _reason: u32) -> u64 {
    // SAFETY: the image supplied the two words of a cached field slot.
    let c = unsafe { calls(p) };
    Field::from_stub(c, base, header, payload)
        .and_then(|f| f.read(c, base))
        .unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn write<const CREATE: bool>(
    p: InstancePtr,
    base: u64,
    header: u64,
    payload: u64,
    value: u64,
    _reason: u32,
) -> u64 {
    // SAFETY: the current frame keeps both the value and the field owner live.
    let c = unsafe { calls(p) };
    let result = Field::from_stub(c, base, header, payload).and_then(|field| {
        if extra(c, base, field.name()).is_some()
            || CREATE && !field.present(c, base)? && !descriptors::extensible(c, base)
        {
            return Err(
                "AOT field creation requires an extensible record with an available slot.".into(),
            );
        }
        field.write(c, base, value, CREATE, false)
    });
    if let Err(e) = result {
        c.fail(e);
    }
    0
}

fn named(c: &mut Calls<'_>, base: u64, key: u32, operation: usize) -> Result<u64, String> {
    let o = object(c, base)?;
    if operation == op::GET_FIELD_OUTSIDE_SLOT {
        if descriptors::accessor(c, base, key).is_some() {
            return Err("Expected an AOT data property outside its field slot.".into());
        }
        return Ok(extra(c, base, key).unwrap_or(UNDEF));
    }
    let field = Field::named(c, o, key)?;
    if operation == op::HAS_EXTRA_PROPERTY {
        return Ok(u64::from(match field {
            Some(field) => {
                field.present(c, base)?
                    || field.row[4] & MAY_EXIST_WITHOUT_STORAGE != 0
                        && extra(c, base, key).is_none()
                        && field.listed(c, base)?
            }
            None => extra(c, base, key).is_some(),
        }));
    }
    let field = field.ok_or(INVALID)?;
    let slot = field.slot(o)?.ok_or(INVALID)?;
    if !slot.deferred() || !field.present(c, base)? {
        return Err("Expected a deferred AOT closure in its field.".into());
    }
    field.read(c, base)
}

#[skathi_macros::aot_fn]
unsafe fn by_key<const OP: usize>(p: InstancePtr, base: u64, key: u32) -> u64 {
    // SAFETY: the field owner belongs to the executing image.
    let c = unsafe { calls(p) };
    named(c, base, key, OP).unwrap_or_else(|e| c.fail(e))
}

fn transition(
    c: &mut Calls<'_>,
    base: u64,
    header: u64,
    payload: u64,
    value: u64,
) -> Result<(), String> {
    let kind = (header >> 32) as u8;
    if kind != slot_kind::TRANSITION {
        return Err(
            "The AOT property cache requires an unsupported extra-property transition.".into(),
        );
    }
    let before = header as u32;
    let after = payload as u32;
    let location = (header >> 48) as u16 as usize;
    let fail = "Invalid AOT inline property transition.";
    let Some(NativeCell::Object(o)) = c.vm.native_cell(base) else {
        return Err(fail.into());
    };
    if Header::kind(o[0]) != ty::FINAL_OBJECT
        || o[0] as u32 != before
        || location != o.len()
        || c.layout.guarded(before)
        || c.layout.guarded(after)
        || c.vm.native_cells.added_keys.contains_key(&base)
        || payload >> 32 != 0
        || !descriptors::extensible(c, base)
    {
        return Err(fail.into());
    }
    let keys = c.layout.inline_keys(before).ok_or(fail)?;
    let (&key, prefix) = c
        .layout
        .inline_keys(after)
        .and_then(|keys| keys.split_last())
        .ok_or(fail)?;
    if keys != prefix || location != 2 + keys.len() || extra(c, base, key).is_some() {
        return Err(fail.into());
    }
    let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(base) else {
        return Err(fail.into());
    };
    c.layout.store(o, key, value)?;
    Ok(())
}

#[skathi_macros::aot_fn]
unsafe fn add(p: InstancePtr, base: u64, header: u64, payload: u64, value: u64, _reason: u32) {
    // SAFETY: the caller holds the object and the new property value during the transition.
    let c = unsafe { calls(p) };
    if let Err(e) = transition(c, base, header, payload, value) {
        c.fail(e);
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::ADD_PROPERTY_BY_SLOT] = add as *const ();
    slots[op::READ_FIELD] = read as *const ();
    slots[op::STORE_FIELD] = write::<false> as *const ();
    slots[op::CREATE_FIELD] = write::<true> as *const ();
    slots[op::ARE_HELD_FIELDS_FILLED] = probe::<{ op::ARE_HELD_FIELDS_FILLED }> as *const ();
    slots[op::ARE_STORES_PASSED_ABOVE] = probe::<{ op::ARE_STORES_PASSED_ABOVE }> as *const ();
    slots[op::HAS_EXTRA_PROPERTY] = by_key::<{ op::HAS_EXTRA_PROPERTY }> as *const ();
    slots[op::GET_FIELD_OUTSIDE_SLOT] = by_key::<{ op::GET_FIELD_OUTSIDE_SLOT }> as *const ();
    slots[op::MATERIALIZE_DEFERRED_CLOSURE] =
        by_key::<{ op::MATERIALIZE_DEFERRED_CLOSURE }> as *const ();
}
