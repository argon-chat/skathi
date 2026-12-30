use super::{
    calls, fields, layout, references, shape, word, Image, InstancePtr, NativeCell, Slot, Words,
    PROGRAM_TABLES,
};
use crate::aot::{
    abi::ty,
    cell::{Extension, Header},
    wide,
};

pub(super) fn find(image: &Image<'_>, o: &Words, key: u32) -> Result<Option<Slot>, String> {
    let Some(ext) = &o.extension else {
        return Ok(None);
    };
    let Some(f) = fields(image, shape(o))?
        .chunks_exact(12)
        .find(|f| f[4] & 0x42 == 2 && word(f, 0) & 0xff_ffff == key)
    else {
        return Ok(None);
    };
    Slot::in_extension(f, ext.words[0])
}

pub(super) fn grow(image: &Image<'_>, o: &mut Words, requested: u64) -> Result<(), String> {
    let record = layout(image, shape(o))?;
    let program = image.section(PROGRAM_TABLES).unwrap();
    let flags = word(record, 0);
    if flags & (1 << 29) == 0 {
        return Err("Expected an AOT object with an extension.".into());
    }
    let end = (program.len() - record.len())
        .checked_sub(4 * ((flags >> 28) as usize & 1))
        .filter(|&n| n >= 16)
        .ok_or("Truncated AOT object extension.")?;
    let first = wide(program, end - 8);
    if o.extension.is_none() {
        let (_, narrow) = references(program, record)?;
        let after = (narrow.as_ptr() as usize)
            .wrapping_sub(program.as_ptr() as usize)
            .wrapping_add(narrow.len());
        let refs = program
            .get(after..)
            .and_then(|b| b.get(..28))
            .ok_or("Invalid AOT extension references.")?;
        let slot = word(refs, 0);
        let at = (slot & 0xff_ffff) as usize;
        let width = match slot >> 24 {
            1 => 8,
            2 => 4,
            _ => return Err("Invalid AOT extension representation.".into()),
        };
        if slot != word(program, end - 16)
            || !at.is_multiple_of(width)
            || at < 16
            || at + width > o.len() * 8
        {
            return Err("Invalid AOT extension storage.".into());
        }
        let masks = [wide(refs, 4), wide(refs, 12), wide(refs, 20)];
        o.attach(Box::new(Extension {
            words: Words::new(65),
            slot,
            masks,
        }));
    }
    let storage = &mut o.extension.as_mut().unwrap().words;
    let old = storage[0];
    let mut bits = old | requested | first;
    storage[0] = bits;
    // The highest granule moves first so unread values remain in place.
    while bits != 0 {
        let bit = 1u64 << (63 - bits.leading_zeros());
        let index = bits.count_ones() as usize;
        if bit & old != 0 {
            storage[index] = storage[(bits & old).count_ones() as usize];
        } else {
            storage[index] = 0;
        }
        bits ^= bit;
    }
    Ok(())
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn ensure(instance: InstancePtr, base: u64, requested: u64) {
    // SAFETY: the allocating property stub holds this compiled object live.
    let c = unsafe { calls(instance) };
    let result = match c.vm.native_cell_mut(base) {
        Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::COMPILED_OBJECT => {
            grow(&c.image, o, requested)
        }
        _ => Err("Expected a compiled AOT receiver for extension storage.".into()),
    };
    if let Err(e) = result {
        c.fail(e);
    } else {
        c.vm.native_store(base);
    }
}
