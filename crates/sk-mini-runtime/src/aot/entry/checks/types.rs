use super::{calls, Calls, Header, NativeCell, Ptr};
use crate::aot::{
    abi::{cell_test, class, ty},
    entry::{constants, objects},
    wide, word, Image, PROGRAM_TABLES,
};
use redjs::webapi::util::{dec_f64, FALSE, NULL, TRUE, UNDEF};

const INTEGER: u16 = 1 << 4;
const WHOLE: u16 = 1 << 5;
const FRACTIONAL: u16 = 1 << 6;
const STRING: u16 = 1 << 7;
const SYMBOL: u16 = 1 << 8;
const BIGINT: u16 = 1 << 9;
const LITERAL_STRING: u16 = 1 << 11;

struct RuntimeType<'a> {
    primitives: u16,
    tests: &'a [[u8; 8]],
    literals: &'a [[u8; 4]],
    range: Option<(i64, i64)>,
}

impl<'a> RuntimeType<'a> {
    fn read(data: &'a [u8]) -> Option<Self> {
        let header = data.get(..8)?;
        let tests = word(header, 4) as u16 as usize;
        let literals = (word(header, 4) >> 16) as usize;
        let (tests, data) = data[8..].split_at_checked(tests * 8)?;
        let (literals, data) = data.split_at_checked(literals * 4)?;
        let range = if header[2] & 1 != 0 {
            let limits = data.get(..16)?;
            Some((wide(limits, 0) as i64, wide(limits, 8) as i64))
        } else {
            None
        };
        Some(Self {
            primitives: word(header, 0) as u16,
            tests: tests.as_chunks().0,
            literals: literals.as_chunks().0,
            range,
        })
    }

    fn accepts_number(&self, n: f64) -> bool {
        // AOTPrimitives.h groups negative zero, infinities and NaNs with untracked whole numbers.
        let kind = if n.abs() < (1u64 << 62) as f64 && (n as i64 as f64).to_bits() == n.to_bits() {
            if self
                .range
                .is_some_and(|(lo, hi)| !(lo..=hi).contains(&(n as i64)))
            {
                return false;
            }
            INTEGER
        } else if n.is_finite() && n.fract() != 0. {
            FRACTIONAL
        } else {
            WHOLE
        };
        self.primitives & kind != 0
    }

    fn accepts(&self, c: &Calls<'_>, value: u64) -> bool {
        match value {
            0 => return false,
            UNDEF => return self.primitives & 1 != 0,
            NULL => return self.primitives & 2 != 0,
            FALSE => return self.primitives & 4 != 0,
            TRUE => return self.primitives & 8 != 0,
            _ => {}
        }
        if let Some(n) = dec_f64(value) {
            return self.accepts_number(n);
        }
        let Some(cell) = c.vm.native_cell(value) else {
            return false;
        };
        let header = super::header(cell);
        let kind = Header::kind(header);
        match cell {
            NativeCell::BigInt(_) => return self.primitives & BIGINT != 0,
            NativeCell::String(s) => {
                if self.literals.is_empty() {
                    return self.primitives & STRING != 0;
                }
                return self.primitives & (STRING | LITERAL_STRING) != 0
                    && self.literals.iter().any(|id| {
                        let units = (0..s.len() as usize).map(|i| s.unit(i).unwrap());
                        constants::compare_literal(&c.image, u32::from_le_bytes(*id), units)
                            == Some(1)
                    });
            }
            NativeCell::Symbol(_) if self.primitives & SYMBOL != 0 => return true,
            _ if kind < ty::OBJECT && kind != ty::SYMBOL => return false,
            _ => {}
        }
        self.tests.iter().any(|test| {
            let operand = word(test, 4);
            match test[0] {
                cell_test::IS_OBJECT => kind >= ty::OBJECT,
                cell_test::IS_CALLABLE => c.callable(value),
                cell_test::CELL_TYPE_IS => (test[1]..=test[2]).contains(&kind),
                cell_test::SHAPE_IN => matches!(cell, NativeCell::Object(o)
                    if kind == ty::COMPILED_OBJECT && has_shape(&c.image, operand, objects::shape(o)) == Some(true)),
                cell_test::INHERITS_CLASS_INFO => has_class(c, cell, operand),
                cell_test::IS_PRISTINE => has_class(c, cell, operand) && pristine(c, value, header),
                cell_test::IS_BUILTIN_CELL => c.bindings.cells.get(operand as usize) == Some(&value),
                cell_test::IS_CLOSURE_OF => matches!(cell, NativeCell::Closure(f) if f.number() == operand),
                cell_test::IS_SYMBOL => kind == ty::SYMBOL && c.vm.native_cells.symbols.get(&operand) == Some(&value),
                cell_test::SHARING_MODE_IS => kind == ty::ARRAY_BUFFER && operand == 0,
                cell_test::IS_NAMESPACE_OF => c.is_namespace_of(value, operand),
                _ => false,
            }
        })
    }
}

fn pristine(c: &Calls<'_>, value: u64, header: u64) -> bool {
    let registry = &c.vm.native_cells;
    header & (1 << 54) != 0
        && !c.layout.guarded(header as u32)
        && !registry.members.contains_key(&value)
        && !registry.descriptors.contains_key(&value)
        && !registry.integrity.contains_key(&value)
}

fn has_class(c: &Calls<'_>, cell: &NativeCell, id: u32) -> bool {
    let header = super::header(cell);
    let kind = Header::kind(header);
    if c.layout.has_class(header as u32, id) {
        return true;
    }
    match id {
        class::ARRAY => kind == ty::ARRAY,
        class::ARRAY_BUFFER => kind == ty::ARRAY_BUFFER,
        class::DATA_VIEW => kind == ty::DATA_VIEW,
        class::DATE => kind == ty::JS_DATE,
        class::ERROR => kind == ty::ERROR_INSTANCE,
        class::FUNCTION => matches!(
            cell,
            NativeCell::Method(..) | NativeCell::Closure(_) | NativeCell::Bound(_)
        ),
        class::BOUND_FUNCTION => matches!(cell, NativeCell::Bound(_)),
        class::MAP => kind == ty::JS_MAP,
        class::SET => kind == ty::JS_SET,
        class::WEAK_MAP => kind == ty::JS_WEAK_MAP,
        class::WEAK_SET => kind == ty::JS_WEAK_SET,
        class::REG_EXP => kind == ty::REG_EXP_OBJECT,
        class::PROMISE => kind == ty::JS_PROMISE,
        class::PROXY => kind == ty::PROXY_OBJECT,
        class::TYPED_ARRAY => (ty::INT8_ARRAY..=ty::BIG_UINT64_ARRAY).contains(&kind),
        _ => {
            [
                class::INT8_ARRAY,
                class::UINT8_ARRAY,
                class::UINT8_CLAMPED_ARRAY,
                class::INT16_ARRAY,
                class::UINT16_ARRAY,
                class::INT32_ARRAY,
                class::UINT32_ARRAY,
                class::FLOAT16_ARRAY,
                class::FLOAT32_ARRAY,
                class::FLOAT64_ARRAY,
                class::BIG_INT64_ARRAY,
                class::BIG_UINT64_ARRAY,
            ]
            .get(kind.wrapping_sub(ty::INT8_ARRAY) as usize)
                == Some(&id)
        }
    }
}

fn has_shape(image: &Image<'_>, offset: u32, shape: u32) -> Option<bool> {
    let test = image
        .section(PROGRAM_TABLES)?
        .get(offset as usize..)?
        .get(..12)?;
    let index = word(test, 0).wrapping_sub(shape);
    if index >= word(test, 4) {
        return Some(false);
    }
    let location = word(test, 8);
    if location == u32::MAX {
        return Some(true);
    }
    let words = image.shape_sets()?.get((location & !7) as usize..)?;
    contains(words, location & 3, index)
}

fn contains(words: &[u8], mode: u32, index: u32) -> Option<bool> {
    let page = index as usize / 64;
    let narrow = |slot: usize| {
        words
            .as_chunks::<2>()
            .0
            .get(slot)
            .copied()
            .map(u16::from_le_bytes)
    };
    let offset = match mode {
        0 => page,
        1 => *words.get(page)? as usize,
        2 => narrow(page)? as usize,
        _ => {
            let head = words.get(..8)?;
            let slot = index
                .wrapping_mul(word(head, 0))
                .checked_shr(word(head, 4))?;
            return Some(u32::from(narrow(4 + slot as usize)?) == index);
        }
    };
    Some(u64::from_le_bytes(*words.as_chunks::<8>().0.get(offset)?) & (1 << (index % 64)) != 0)
}

fn accepts(c: &Calls<'_>, value: u64, offset: u32) -> Option<bool> {
    let data = c.image.section(PROGRAM_TABLES)?.get(offset as usize..)?;
    Some(RuntimeType::read(data)?.accepts(c, value))
}

pub(super) unsafe extern "sysv64" fn value_has_type(p: Ptr, value: u64, offset: u32) -> usize {
    // SAFETY: this leaf operation reads the active instance's immutable type record.
    let c = unsafe { calls(p) };
    match accepts(c, value, offset) {
        Some(found) => usize::from(found),
        None => {
            c.fail(format!("Invalid AOT runtime type at offset {offset}."));
            0
        }
    }
}

pub(super) unsafe extern "sysv64" fn stop_unless_value_has_type(
    p: Ptr,
    proof: u32,
    offset: u32,
    value: u64,
) {
    // SAFETY: this leaf operation reads the active instance's immutable type record.
    let c = unsafe { calls(p) };
    if accepts(c, value, offset) != Some(true) {
        c.fail(format!(
            "AOT type check failed for {value:#x} at type offset {offset} (proof {proof:#x})."
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::{callbacks, tests::fixture};

    #[test]
    fn numeric_types_and_range_follow_optional_record_data() {
        let mut bytes = vec![INTEGER as u8, 0, 1, 0, 1, 0, 1, 0];
        bytes.extend([0; 12]);
        bytes.extend((-7i64).to_le_bytes());
        bytes.extend(9i64.to_le_bytes());
        assert!(RuntimeType::read(&bytes[..35]).is_none());
        let mut t = RuntimeType::read(&bytes).unwrap();
        for n in [-7., 0., 9.] {
            assert!(t.accepts_number(n));
        }
        for n in [-8., 10., -0., 0.5, f64::NAN] {
            assert!(!t.accepts_number(n));
        }
        t.primitives = WHOLE;
        for n in [-0., f64::NAN, f64::INFINITY, (1u64 << 62) as f64] {
            assert!(t.accepts_number(n));
        }
        assert!(!t.accepts_number(0.));
        t.primitives = FRACTIONAL;
        assert!(t.accepts_number(-0.5));
        assert!(!t.accepts_number(f64::NAN));
    }

    #[test]
    fn shape_membership_handles_flat_paged_and_hashed_sets() {
        let mut words = [0; 16];
        words[8] = 4;
        assert_eq!(contains(&words, 0, 66), Some(true));
        words[0] = 1;
        for mode in [1, 2] {
            assert_eq!(contains(&words, mode, 2), Some(true));
            assert_eq!(contains(&words, mode, 3), Some(false));
        }
        words[..8].copy_from_slice(&((31u64 << 32) | 1).to_le_bytes());
        assert_eq!(contains(&words, 3, 4), Some(true));
        assert_eq!(contains(&words, 3, 8), Some(false));
        assert_eq!(contains(&words[..8], 3, 4), None);
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn runtime_types_match_literals_and_cell_identity() {
        fixture("(a: { label:string }){return a.label}", |m, f| {
            let a = m.array(&[]).unwrap();
            let s = m.string("label").unwrap();
            let other = m.string("labels").unwrap();
            // SAFETY: the owner stays pinned until the callback has returned.
            unsafe { m.context() };
            callbacks::with_frame(&mut m.vm, |c| {
                let id = c.layout.lookup(&c.image, "label").unwrap();
                let literals = [id.to_le_bytes()];
                let mut t = RuntimeType {
                    primitives: LITERAL_STRING,
                    tests: &[],
                    literals: &literals,
                    range: None,
                };
                assert!(t.accepts(c, s.bits));
                assert!(!t.accepts(c, other.bits));
                let mut tests = [[0u8; 8]; 2];
                tests[0][0] = cell_test::IS_PRISTINE;
                tests[0][4..].copy_from_slice(&class::ARRAY.to_le_bytes());
                tests[1][0] = cell_test::IS_CLOSURE_OF;
                tests[1][4..].copy_from_slice(&1u32.to_le_bytes());
                t.tests = &tests;
                assert!(t.accepts(c, a.bits));
                assert!(t.accepts(c, f.bits));
                assert!(!t.accepts(c, TRUE));
                assert!(!t.accepts(c, 0));
                let host_class = |name| {
                    crate::aot::abi::host::CLASSES
                        .iter()
                        .find(|(_, class)| *class == name)
                        .unwrap()
                        .0
                };
                let file = c.layout.object(Some(host_class("File")), vec![], &[])?;
                assert!(c.layout.has_class(file[0] as u32, host_class("Blob")));
                assert!(!c.layout.has_class(file[0] as u32, class::ARRAY));
                let program = c.image.section(PROGRAM_TABLES).unwrap();
                let types = crate::aot::range(program, 68, 4).unwrap();
                let offset = 4 + word(types, 0).div_ceil(32) as usize * 8;
                let number = types[offset..]
                    .chunks_exact(4)
                    .map(|row| word(row, 0))
                    .find(|&at| word(program, at as usize) as u16 == (INTEGER | WHOLE | FRACTIONAL))
                    .unwrap();
                // SAFETY: the parsed type offset and both values belong to the active image.
                unsafe {
                    let n = redjs::webapi::util::enc_i32(42);
                    assert_eq!(
                        c.run_native(|p| value_has_type(p.cast(), n, number) as u64)?,
                        1
                    );
                    assert_eq!(
                        c.run_native(|p| value_has_type(p.cast(), s.bits, number) as u64)?,
                        0
                    );
                    assert!(c
                        .run_native(|p| {
                            stop_unless_value_has_type(p.cast(), 0, number, s.bits);
                            0
                        })
                        .is_err());
                }
                // SAFETY: an invalid offset must fail through the active guard without reading memory.
                assert!(c
                    .run_native(|p| unsafe { value_has_type(p.cast(), a.bits, u32::MAX) as u64 })
                    .is_err());
                Ok(())
            })
            .unwrap();
        });
    }
}
