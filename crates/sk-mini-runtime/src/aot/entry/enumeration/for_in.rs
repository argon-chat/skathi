use super::{
    calls, descriptors, objects, properties, Calls, InstancePtr, NativeCell, OperationResult,
    ENTRY_COUNT, NULL, UNDEF,
};
use crate::aot::abi::{op, ty};
use crate::aot::cell::{Header, Words};
use rustc_hash::FxHashSet;

const PREFIX: usize = 8;

pub(in crate::aot::entry) fn create(c: &mut Calls<'_>, mut base: u64) -> Result<u64, String> {
    let mut names = vec![];
    let mut seen = FxHashSet::default();
    let mut ordered = vec![];
    for _ in 0..256 {
        if matches!(base, NULL | UNDEF) {
            break;
        }
        if let Some(cell @ NativeCell::Object(o)) = c.vm.native_cell(base)
            && matches!(Header::kind(o[0]), ty::FINAL_OBJECT | ty::COMPILED_OBJECT)
            && base != c.globals.object.bits
        {
            let mut keys = super::object_keys(c, base, cell, o)?;
            super::merge_added(c, base, &mut keys);
            for key in keys {
                if c.image.is_symbol(key)
                    || objects::own_from(c, base, key, Some(cell))?.is_none()
                    || !seen.insert(key)
                    || !descriptors::is_enumerable(c, base, key)
                {
                    continue;
                }
                let name = c.layout.name_ref(&c.image, key).ok_or(super::INVALID)?;
                ordered.push((super::index(&name), key));
            }
            ordered.sort_by_key(|&(index, _)| index);
            for (_, key) in ordered.drain(..) {
                names.push(c.property_name(key)?);
            }
        } else {
            for prop in properties(c, base, true, false)? {
                let key = prop.id(c)?;
                if !seen.insert(key) || !descriptors::property_is_enumerable(c, base, key)? {
                    continue;
                }
                names.push(prop.js_name(c)?);
            }
        }
        base = objects::parent(c, base);
    }
    // Leave endOwnPropertyIndex and the structure cache zero. Recheck each name on advance.
    let mut words = Words::new(PREFIX + names.len());
    words[0] = Header::enumerator().bits();
    words[1] = words.address() + PREFIX as u64 * 8;
    words[4] = names.len() as u64;
    words[PREFIX..].copy_from_slice(&names);
    c.vm.alloc_image_cell(NativeCell::Object(words))
}

pub(in crate::aot::entry) fn advance(
    c: &mut Calls<'_>,
    enumerator: u64,
    base: u64,
    mut position: u64,
) -> Result<(u64, u64), String> {
    loop {
        let Some(NativeCell::Object(o)) = c.vm.native_cell(enumerator) else {
            return Err("Expected an AOT property enumerator.".into());
        };
        let names = o.get(PREFIX..).ok_or("Invalid AOT property enumerator.")?;
        let Some(&name) = names.get(position as usize) else {
            return Ok((0, names.len() as u64));
        };
        let key = descriptors::primitive_key(c, name)?;
        let mut current = super::super::boxed::object(c, base)?;
        for _ in 0..256 {
            if current == NULL {
                break;
            }
            if let Some(desc) = descriptors::own(c, current, key)? {
                if desc.attrs & descriptors::ENUMERABLE != 0 {
                    return Ok((name, position));
                }
                break;
            }
            current = objects::parent(c, current);
        }
        position += 1;
    }
}

#[skathi_macros::aot_fn]
unsafe fn enumerate(instance: InstancePtr, base: u64) -> OperationResult {
    // SAFETY: the stub keeps the source object live during enumeration.
    let c = unsafe { calls(instance) };
    let value = create(c, base).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[repr(C)]
struct Step {
    name: u64,
    position: u64,
}

#[skathi_macros::aot_fn]
unsafe fn next(instance: InstancePtr, enumerator: u64, base: u64, position: u64) -> Step {
    // SAFETY: the name and the current position are returned in the two result registers.
    let c = unsafe { calls(instance) };
    let (name, position) = advance(c, enumerator, base, position).unwrap_or_else(|e| {
        c.fail(e);
        (0, 0)
    });
    Step { name, position }
}

#[skathi_macros::aot_fn]
unsafe fn get(instance: InstancePtr, base: u64, key: u64, _enumerator: u64) -> OperationResult {
    // SAFETY: the name is held by the current enumerator.
    let c = unsafe { calls(instance) };
    let value = super::super::keyed::read(c, base, key).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::GET_PROPERTY_ENUMERATOR] = enumerate as *const ();
    slots[op::ENUMERATOR_NEXT] = next as *const ();
    slots[op::ENUMERATOR_GET_BY_VAL] = get as *const ();
}

#[cfg(test)]
mod tests {
    use crate::aot::entry::tests::fixture;
    use crate::aot::Value;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn enumerable_keys_include_inherited_names_once() {
        fixture(
            "(o: Record<string,number>) { if(o.b<0)return 0;const x=Object.create(o); x.a=5; x.c=7; let n=0; for(const key in x) n+=x[key]; return n; }",
            |m, f| {
                let item = m
                    .object(&[("a", Value::number(1.)), ("b", Value::number(3.))])
                    .unwrap();
                // SAFETY: the loop visits a finite chain of ordinary objects.
                let got = unsafe { m.call(f, &[item]) }.unwrap();
                assert_eq!(got.as_number(), Some(15.));
            },
        );
    }
}
