use super::*;
use crate::aot::cell::NativeCell;

// JSFinalObject reserves two words of its 512-byte inline allocation for the header.
const MAX_COLUMNS: usize = 512 / 8 - 2;

fn index(key: &str) -> bool {
    key.parse::<u32>()
        .is_ok_and(|n| n != u32::MAX && n.to_string() == key)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_row_shape(
    g: G,
    proto: u64,
    names: *const G,
    n: u32,
    offsets: *mut u32,
) -> u64 {
    let count = n as usize;
    if !(1..=MAX_COLUMNS).contains(&count) || names.is_null() || offsets.is_null() {
        return 0;
    }
    // SAFETY: the SQLite bridge holds all n atoms alive until this call returns.
    let keys = unsafe { slice(names, count) };
    let mut fields = BTreeMap::new();
    for &name in keys {
        if name.is_null() {
            return 0;
        }
        let key = unsafe { props::key(name) };
        if index(key) {
            return 0;
        }
        fields.insert(key.to_owned(), U);
    }
    // Offsets index the ordered fields of the witness. Duplicate columns share one slot.
    for (i, &name) in keys.iter().enumerate() {
        let key = unsafe { props::key(name) };
        let Some(slot) = fields.keys().position(|k| k == key) else {
            return 0;
        };
        // SAFETY: the caller provided n writable offsets.
        unsafe { offsets.add(i).write(slot as u32) };
    }
    let m = unsafe { vm(g) };
    let base = dec(proto);
    let proto = match m.cell(base) {
        None
        | Some(
            Cell::Str(_)
            | Cell::Aot(NativeCell::String(_) | NativeCell::BigInt(_) | NativeCell::Symbol(_)),
        ) => None,
        Some(_) => Some(base),
    };
    enc(m.alloc(Cell::Obj(Box::new(Object {
        fields,
        proto,
        ..Default::default()
    }))))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_row_make(
    g: G,
    witness: u64,
    offsets: *const u32,
    values: *const u64,
    n: u32,
) -> u64 {
    let count = n as usize;
    if !(1..=MAX_COLUMNS).contains(&count) || offsets.is_null() || values.is_null() {
        return 0;
    }
    let m = unsafe { vm(g) };
    let Some(Cell::Obj(shape)) = m.cell(dec(witness)) else {
        return 0;
    };
    if shape.fields.is_empty() || shape.fields.len() > count {
        return 0;
    }
    let mut slots = [U; MAX_COLUMNS];
    // SAFETY: the caller retained the witness and provided one offset and value per column.
    let (offsets, values) = unsafe { (slice(offsets, count), slice(values, count)) };
    for (&offset, &value) in offsets.iter().zip(values) {
        if offset as usize >= shape.fields.len() {
            return 0;
        }
        slots[offset as usize] = dec(value);
    }
    let mut fields = shape.fields.clone();
    for (dest, value) in fields.values_mut().zip(slots) {
        *dest = value;
    }
    let proto = shape.proto;
    enc(m.alloc(Cell::Obj(Box::new(Object {
        fields,
        proto,
        ..Default::default()
    }))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(m: &mut Vm, proto: V, names: &[&str]) -> (u64, Vec<u32>) {
        let g = m.red_ctx();
        let mut offsets = vec![u32::MAX; names.len()];
        // SAFETY: all atoms and output slots live through the synchronous bridge call.
        unsafe {
            let atoms: Vec<_> = names
                .iter()
                .map(|key| glue::rjs_atom8(g, key.as_ptr(), key.len()))
                .collect();
            let witness = glue::rjs_row_shape(
                g,
                enc(proto),
                atoms.as_ptr(),
                names.len() as u32,
                offsets.as_mut_ptr(),
            );
            for atom in atoms {
                glue::rjs_atom_free(g, atom);
            }
            (witness, offsets)
        }
    }

    fn row(m: &mut Vm, witness: u64, offsets: &[u32], values: &[V]) -> u64 {
        assert_eq!(offsets.len(), values.len());
        let values: Vec<_> = values.iter().copied().map(enc).collect();
        // SAFETY: both slices have exactly one element per column.
        unsafe {
            glue::rjs_row_make(
                m.red_ctx(),
                witness,
                offsets.as_ptr(),
                values.as_ptr(),
                values.len() as u32,
            )
        }
    }

    #[test]
    fn rows_reuse_keys_without_sharing_values_and_preserve_the_prototype() {
        let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let proto = m.object(None);
        m.set(proto, "inherited", num(17.));
        let (witness, offsets) = shape(&mut m, proto, &["z", "a", "z", "__proto__", "text"]);
        assert_ne!(witness, 0);
        assert_eq!(offsets[0], offsets[2]);
        m.scoped_roots(&[dec(witness)], |m| {
            m.collect(true);
            let text = m.string("kept".into());
            let first = dec(row(m, witness, &offsets, &[num(1.), N, num(3.), F, text]));
            let second = dec(row(
                m,
                witness,
                &offsets,
                &[num(9.), num(4.), num(7.), T, U],
            ));
            assert_ne!(first, second);
            m.scoped_roots(&[first, second], |m| {
                m.collect(true);
                assert_eq!(m.get(first, "inherited"), num(17.));
                assert_eq!(m.get(first, "__proto__"), F);
                assert_eq!(m.get(first, "z"), num(3.));
                assert_eq!(m.get(first, "a"), N);
                assert_eq!(m.get(second, "z"), num(7.));
                assert_eq!(m.get(second, "a"), num(4.));
                let string = m.get(first, "text");
                assert_eq!(m.str_ref(string), Some("kept"));
                assert_eq!(m.get(dec(witness), "z"), U);
            });
        });
    }

    #[test]
    fn unsuitable_rows_leave_the_fallback_in_charge() {
        let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        for names in [
            &[][..],
            &["0"],
            &["a", "4294967294"],
            &["x"; MAX_COLUMNS + 1],
        ] {
            let (witness, offsets) = shape(&mut m, U, names);
            assert_eq!(witness, 0);
            assert!(offsets.iter().all(|&n| n == u32::MAX));
        }
        let (witness, offsets) = shape(&mut m, N, &["00", "+2", "4294967295", ""]);
        assert_ne!(witness, 0);
        assert_eq!(row(&mut m, witness, &[0, 1, 2, u32::MAX], &[N; 4]), 0);
        let object = dec(row(&mut m, witness, &offsets, &[T, F, N, num(4.)]));
        assert_eq!(m.get(object, "00"), T);
        assert_eq!(m.get(object, "+2"), F);
        assert_eq!(m.get(object, ""), num(4.));
        assert_eq!(m.props(object).unwrap().proto, None);
    }
}
