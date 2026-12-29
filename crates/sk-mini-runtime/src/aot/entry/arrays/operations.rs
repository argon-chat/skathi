use super::super::{
    classes, descriptors, intrinsics::ARRAY_PROTOTYPE, keyed, numbers, objects, typed,
};
use super::{
    access, calls, dec_f64, enc_f64, make, method, read, run, search, take, Array, Kind,
    NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT, NULL, UNDEF,
};
use crate::aot::abi::js;
use crate::aot::abi::op;
use crate::aot::word;

op!(word from_view(c, source:u64, request:u32) {
    let Some(handle) = typed::view(c,source) else { return Ok(0) };
    let Some(k) = c.vm.aot_view_kind(handle) else {return Ok(0)};
    let len = c.vm.items(handle).unwrap().len();
    let room = len + (request >> 1) as usize;
    if room >= 0x1000_0000 {
        return Ok(0);
    }
    let kind = match (request & 1,k) {
        (0,1..=6) => Kind::Int32,
        (0,8 | 9) => Kind::Double,
        _ => Kind::Boxed,
    };
    let items = (0..len).map(|i| c.vm.aot_typed_get(handle,i)
        .ok_or("Missing AOT typed array element.")).collect::<Result<Vec<_>,_>>()?;
    make(c,Array::literal(kind,&items,room|1)?)
});

op!(word index_double(c, base:u64, needle:f64) {
    let a = read(c,base)?;
    Ok(a.elements().position(|v| dec_f64(v) == Some(needle)).map_or(u64::MAX,|i| i as u64))
});

op!(word index_int(c, base:u64, needle:u64) {
    let a = read(c,base)?;
    Ok(a.elements().position(|v| v == needle).map_or(u64::MAX,|i| i as u64))
});

op!(value index_string(c, base:u64, needle:u64, from:usize) {
    let a = read(c,base)?;
    Ok(a.elements().enumerate().skip(from).find(|&(_,v)| c.equal(v,needle,false)).map_or(u64::MAX,|(i,_)|i as u64))
});

op!(value search_any(c, base:u64, needle:u64, from:u64, answers_index:u32) {
    if !matches!(c.vm.native_cell(base),Some(NativeCell::Array(_))) {
        return Ok(0);
    }
    let start = enc_f64(numbers::coerce(c,from)?);
    search(c,if answers_index == 0 {js::ARRAY_PROTO_INCLUDES} else {js::ARRAY_PROTO_INDEX_OF},base,&[needle,start])
});

op!(value sort_default(c,base:u64) {
    method(c,js::ARRAY_PROTO_SORT,base,&[])
});

op!(word shift_start(c,base:u64) {
    take(c,base,false)?;
    Ok(0)
});

fn sort_numeric(
    c: &mut super::Calls<'_>,
    base: u64,
    keys: u64,
    direction: i32,
) -> Result<u64, String> {
    let a = read(c, base)?;
    let keys = read(c, keys)?;
    if !a.allows_bulk_writes() || keys.len() < a.len() || descriptors::frozen(c, base) {
        return Ok(0);
    }
    let mut pairs = Vec::with_capacity(a.len());
    for (item, key) in a.elements().zip(keys.elements()) {
        let Some(n) = dec_f64(key).filter(|n| !n.is_nan()) else {
            return Ok(0);
        };
        if item == 0 {
            return Ok(0);
        }
        pairs.push((item, n));
    }
    pairs.sort_by(|a, b| {
        let order = a.1.partial_cmp(&b.1).unwrap();
        if direction < 0 {
            order.reverse()
        } else {
            order
        }
    });
    super::mutate(c, base, |a| {
        for (i, (value, _)) in pairs.into_iter().enumerate() {
            a.put(i, value)?;
        }
        Ok(1)
    })
}

op!(word sort_numbers(c, base:u64, direction:i32) {
    sort_numeric(c,base,base,direction)
});
op!(word sort_by_keys(c, base:u64, keys:u64, direction:i32) {
    sort_numeric(c,base,keys,direction)
});

op!(value sort_keys(c,len:usize) {
    let n = len.max(32);
    make(c,Array::holes(Kind::Boxed,n,n|1)?)
});

pub(in crate::aot::entry) fn default_array_iterator(
    c: &mut super::Calls<'_>,
    base: u64,
) -> Result<bool, String> {
    let proto = c.bindings.intrinsics[&ARRAY_PROTOTYPE].bits;
    if !matches!(c.vm.native_cell(base), Some(NativeCell::Array(_)))
        || objects::parent(c, base) != proto
        || c.vm
            .native_cells
            .accessors
            .get(&base)
            .is_some_and(|map| !map.is_empty())
    {
        return Ok(false);
    }
    let key = descriptors::property_key(c, c.bindings.intrinsics[&js::SYMBOL_ITERATOR].bits)?;
    let iter = c.bindings.intrinsics[&js::ARRAY_ITERATOR_PROTOTYPE].bits;
    let next = c.layout.intern(&c.image, "next")?;
    Ok(objects::own(c, base, key)?.is_none()
        && descriptors::accessor(c, proto, key).is_none()
        && objects::own(c, proto, key)?
            == Some(c.bindings.intrinsics[&js::ARRAY_PROTO_VALUES].bits)
        && descriptors::accessor(c, iter, next).is_none()
        && objects::own(c, iter, next)?
            == Some(c.bindings.intrinsics[&js::ARRAY_ITERATOR_PROTO_NEXT].bits))
}

op!(word fast_iterator(c,base:u64) {
    default_array_iterator(c, base).map(u64::from)
});

op!(value species(c,length:u64,base:u64) {
    let n = dec_f64(length).filter(|x| *x == *x as u32 as f64).ok_or("Invalid array length.")? as usize;
    let standard = c.bindings.intrinsics[&js::ARRAY].bits;
    if access::is_array(c,base) {
        let key = c.layout.intern(&c.image,"constructor")?;
        if let Some(ctor) = objects::get(c,base,key)? && ctor != UNDEF {
            if !matches!(c.vm.native_cell(ctor),Some(cell) if !matches!(cell, NativeCell::String(_) | NativeCell::Symbol(_) | NativeCell::BigInt(_))) {
                return Err("The array constructor must be an object.".into());
            }
            let species = keyed::read(c,ctor,c.bindings.intrinsics[&js::SYMBOL_SPECIES].bits)?;
            if !matches!(species,NULL|UNDEF) && species != standard {
                return classes::construct(c,species,species,&[length]);
            }
        }
    }
    let kind = if n == 0 {Kind::Boxed}
        else if matches!(c.vm.native_cell(base),Some(NativeCell::Array(a)) if a.kind()==Kind::Double) {Kind::Double}
        else {Kind::Int32};
    make(c,Array::holes(kind,n,n|1)?)
});

op!(word review(c,profile:usize,base:u64) {
    let layout = c.image.records(45,4)?;
    if layout.len() != 4 {
        return Err("Missing array allocation profile layout.".into());
    }
    let distance = word(layout,0) as usize;
    let statics = &mut c.layout.words[c.layout.statics.clone()];
    let offset = profile.checked_sub(statics.as_ptr() as usize).ok_or("Invalid array profile.")?;
    if distance == 0 || !(offset|distance).is_multiple_of(8) ||
        offset.checked_add(distance).is_none_or(|end|end/8 >= statics.len()) {
        return Err("The array allocation profile is outside its static storage.".into());
    }
    let previous = statics[(offset + distance)/8];
    let mut profile = statics[offset/8].to_le_bytes();
    if let Some(NativeCell::Array(a)) = c.vm.native_cell(previous) {
        // The profile stores a preferred capacity and shape plus a 16-bit countdown.
        profile[0] = (a.len().min(25) | 1) as u8;
        profile[1] = profile[1].max(a.kind() as u8 & !1);
    }
    profile[2] = if profile[1] == 0 {0} else {63};
    profile[3] = 0;
    statics[offset/8] = u64::from_le_bytes(profile);
    statics[(offset+distance)/8] = base;
    Ok(0)
});

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::NEW_ARRAY_OF_VIEW] = from_view as *const ();
    slots[op::ARRAY_INDEX_OF_DOUBLE] = index_double as *const ();
    slots[op::ARRAY_INDEX_OF_INT32] = index_int as *const ();
    slots[op::ARRAY_INDEX_OF_STRING] = index_string as *const ();
    slots[op::ARRAY_SORT_IN_DEFAULT_ORDER] = sort_default as *const ();
    slots[op::ARRAY_SEARCH_OF_ANY_VALUE] = search_any as *const ();
    slots[op::SHIFT_ARRAY_START] = shift_start as *const ();
    slots[op::SORT_KEY_ARRAY] = sort_keys as *const ();
    slots[op::SORT_NUMBERS] = sort_numbers as *const ();
    slots[op::SORT_BY_KEYS] = sort_by_keys as *const ();
    slots[op::REVIEW_ARRAY_SITE] = review as *const ();
    slots[op::READS_ITERATOR_OF_LIST_UNSEEN] = fast_iterator as *const ();
    slots[op::ARRAY_SPECIES_CREATE] = species as *const ();
}

#[cfg(test)]
mod tests {
    use crate::aot::entry::tests::fixture;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_of_view_preserves_numeric_kind() {
        fixture(
            r#"() {
            const xs = new Float64Array([2.5, 3.25, NaN]);
            const a = [...xs, 7];
            const b = [...new Uint8Array([0,2,4,0]), 8];
            return [a.join(), b.join(), a.includes(NaN), b.indexOf(4)].join("|");
        }"#,
            |m, f| {
                // SAFETY: all arrays and views are local, and all elements are primitives.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "2.5,3.25,NaN,7|0,2,4,0,8|true|2");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_searches_and_sorts_strings() {
        fixture(
            r#"(needle:string) {
            const a=["zz","xx","aa","xx"];
            const i=a.indexOf(needle,2);
            return [i,a.includes(needle),a.sort().join()].join("|");
        }"#,
            |m, f| {
                for (s, want) in [
                    ("xx", "3|true|aa,xx,xx,zz"),
                    ("zz", "-1|true|aa,xx,xx,zz"),
                    ("AB", "-1|false|aa,xx,xx,zz"),
                ] {
                    let arg = m.string(s).unwrap();
                    // SAFETY: the string stays rooted throughout search and sort.
                    let result = unsafe { m.call(f, &[arg]) }.unwrap();
                    assert_eq!(m.text(&result).unwrap(), want);
                }
            },
        );
    }
}
