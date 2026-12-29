use super::{fields, shape, word, Image, Words};
use crate::aot::{abi::ty, cage, cell::Header};
use redjs::webapi::util::{dec_f64, enc_bool, enc_f64, enc_i32, is_cell, FALSE, NULL, TRUE, UNDEF};

const INVALID: &str = "Invalid AOT reference layout.";
pub(in super::super) const MIN_CELL: u32 = 1 << 21;

// Each reference list starts with counts for boxed, full cell and narrow cell offsets.
pub(in super::super) fn references<'a>(
    program: &'a [u8],
    record: &[u8],
) -> Result<(&'a [u8], &'a [u8]), String> {
    let relative = word(record, 24) as i32;
    if relative == 0 {
        return Ok((&[], &[]));
    }
    let refs = program
        .len()
        .checked_sub(record.len())
        .and_then(|at| at.checked_add_signed(relative as isize))
        .and_then(|at| program.get(at..))
        .filter(|r| r.len() >= 12)
        .ok_or(INVALID)?;
    let split = 12 + 4 * (word(refs, 0) as usize + word(refs, 4) as usize);
    let end = split + 4 * word(refs, 8) as usize;
    Ok((
        refs.get(12..split).ok_or(INVALID)?,
        refs.get(split..end).ok_or(INVALID)?,
    ))
}

pub(in super::super) fn encode_cell(value: u64) -> Result<u32, String> {
    let delta = value.wrapping_sub(cage::base());
    if !is_cell(value)
        || delta & 7 != 0
        || !(MIN_CELL as u64..=u32::MAX as u64).contains(&(delta >> 3))
    {
        return Err("Expected an aligned AOT cell inside the compressed heap.".into());
    }
    Ok((delta >> 3) as u32)
}

// SlotRepresentation values in the image.
const BOXED: u8 = 0;
const CELL: u8 = 1;
const CELL32: u8 = 2;
const OPTIONAL_CELL32: u8 = 3;
const INT32: u8 = 4;
const OPTIONAL_INT32: u8 = 5;
const UINT32: u8 = 6;
const INT64: u8 = 7;
const OPTIONAL_INT64: u8 = 8;
const DOUBLE: u8 = 9;
const OPTIONAL_DOUBLE: u8 = 10;
const FLOAT: u8 = 11;
const BOOLEAN: u8 = 12;
const OPTIONAL_BOOLEAN: u8 = 13;
const UINT8: u8 = 14;
const INT8: u8 = 15;
const UINT16: u8 = 16;
const INT16: u8 = 17;
const DEFERRED: u8 = 18;

const MAX_INTEGER: i64 = (1 << 62) - 1;
const MIN_INT32: i64 = i32::MIN as i64 + 5;
const ABSENT_INT32: u64 = 0x8000_0001;

pub(in super::super) struct Slot {
    offset: usize,
    mask: u64,
    repr: u8,
}

impl Slot {
    pub(super) fn needs_closure(&self, object: &[u64]) -> bool {
        self.repr == DEFERRED && self.raw(object) == 0
    }

    pub(super) fn deferred(&self) -> bool {
        self.repr == DEFERRED
    }

    pub(super) fn needs_key_order(&self, object: &[u64]) -> bool {
        self.repr == INT32 && self.raw(object) == ABSENT_INT32
    }

    pub(super) fn environment(encoded: u32, object: &[u64]) -> Result<u64, String> {
        let mut field = [0; 12];
        field[8..].copy_from_slice(&encoded.to_le_bytes());
        let slot = Self::parse(&field, object.len())?;
        if !matches!(slot.repr, CELL | CELL32) {
            return Err("Invalid AOT closure environment representation.".into());
        }
        slot.read(object)?
            .ok_or_else(|| "Missing AOT closure environment.".into())
    }

    pub(super) fn in_extension(field: &[u8], bits: u64) -> Result<Option<Self>, String> {
        let offset = (word(field, 8) & 0xff_ffff) as usize;
        if !(8..520).contains(&offset) {
            return Err("Invalid AOT extension field.".into());
        }
        let bit = 1u64 << (offset / 8 - 1);
        if bits & bit == 0 {
            return Ok(None);
        }
        let mut inline = [0; 12];
        inline.copy_from_slice(field);
        inline[4] &= !2;
        let index = 1 + (bits & (bit - 1)).count_ones();
        let at = index * 8 + (offset as u32 & 7);
        inline[8..11].copy_from_slice(&at.to_le_bytes()[..3]);
        Self::parse_at(&inline, 65, 8).map(Some)
    }

    pub(in super::super) fn parse(field: &[u8], len: usize) -> Result<Self, String> {
        Self::parse_at(field, len, 16)
    }

    pub(in super::super) fn variable(encoded: u32, len: usize) -> Result<Self, String> {
        let mut field = [0; 12];
        field[8..].copy_from_slice(&encoded.to_le_bytes());
        Self::parse_at(&field, len, 0)
    }

    fn parse_at(field: &[u8], len: usize, first: usize) -> Result<Self, String> {
        let offset = word(field, 8) as usize & 0xff_ffff;
        let repr = field[11];
        let width = match repr {
            BOOLEAN | OPTIONAL_BOOLEAN | UINT8 | INT8 => 1,
            UINT16 | INT16 => 2,
            CELL32 | OPTIONAL_CELL32 | INT32 | OPTIONAL_INT32 | UINT32 | FLOAT | DEFERRED => 4,
            BOXED | CELL | INT64 | OPTIONAL_INT64 | DOUBLE | OPTIONAL_DOUBLE => 8,
            _ => return Err(format!("Unsupported AOT field representation {repr}.")),
        };
        if field[4] & 2 != 0 || offset < first || !offset.is_multiple_of(width) || offset / 8 >= len
        {
            return Err(format!(
                "Expected an inline AOT field at offset {offset}, representation {repr}."
            ));
        }
        Ok(Self {
            offset,
            mask: u64::MAX >> (64 - width * 8),
            repr,
        })
    }

    pub(super) fn find(
        image: &Image<'_>,
        object: &Words,
        key: u32,
    ) -> Result<Option<Self>, String> {
        if Header::kind(object[0]) != ty::COMPILED_OBJECT || key == 0 || key > 0xff_ffff {
            return Ok(None);
        }
        fields(image, shape(object))?
            .chunks_exact(12)
            .find(|f| f[4] & 0x42 == 0 && word(f, 0) & 0xff_ffff == key)
            .map(|field| Self::parse(field, object.len()))
            .transpose()
    }

    pub(super) fn needs_absent_marker(&self) -> bool {
        matches!(self.repr, OPTIONAL_INT32 | OPTIONAL_INT64 | OPTIONAL_DOUBLE)
    }

    pub(super) fn boxed_word(&self) -> Option<usize> {
        (self.repr == BOXED).then_some(self.offset / 8)
    }

    fn raw(&self, object: &[u64]) -> u64 {
        (object[self.offset / 8] >> (self.offset % 8 * 8)) & self.mask
    }

    // Absent, undefined and null have distinct encodings in optional numeric slots.
    fn markers(&self) -> Option<[u64; 3]> {
        match self.repr {
            OPTIONAL_INT32 => Some([ABSENT_INT32, 0x8000_0002, 0x8000_0003]),
            OPTIONAL_INT64 => Some([0x4002 << 48, 0x4000 << 48, 0x4001 << 48]),
            OPTIONAL_DOUBLE => Some([0x7ffc << 48, 0x7ffa << 48, 0x7ffb << 48]),
            OPTIONAL_BOOLEAN | OPTIONAL_CELL32 => Some([0, UNDEF, NULL]),
            DEFERRED => Some([1, UNDEF, NULL]),
            _ => None,
        }
    }

    pub(super) fn absent(&self, object: &[u64]) -> bool {
        let bits = self.raw(object);
        match self.repr {
            BOXED | CELL | CELL32 => bits == 0,
            _ => self.markers().is_some_and(|m| bits == m[0]),
        }
    }

    pub(in super::super) fn read(&self, object: &[u64]) -> Result<Option<u64>, String> {
        let bits = self.raw(object);
        if self.absent(object) {
            return Ok(None);
        }
        if let Some([_, undefined, null]) = self.markers() {
            if bits == undefined {
                return Ok(Some(UNDEF));
            }
            if bits == null {
                return Ok(Some(NULL));
            }
        }
        let value = match self.repr {
            BOXED | CELL | OPTIONAL_BOOLEAN => bits,
            DEFERRED if bits == 0 => {
                return Err("A deferred AOT closure needs materialization.".into())
            }
            CELL32 | OPTIONAL_CELL32 | DEFERRED => {
                if bits < u64::from(MIN_CELL) {
                    return Err("Invalid compressed AOT reference.".into());
                }
                cage::base() + (bits << 3)
            }
            INT32 | OPTIONAL_INT32 => enc_i32(bits as i32),
            UINT32 => enc_f64(bits as f64),
            INT64 | OPTIONAL_INT64 => enc_f64(bits as i64 as f64),
            DOUBLE | OPTIONAL_DOUBLE => enc_f64(number(f64::from_bits(bits))),
            FLOAT => enc_f64(number(f32::from_bits(bits as u32) as f64)),
            BOOLEAN => enc_bool(bits != 0),
            UINT8 | UINT16 => enc_i32(bits as i32),
            INT8 => enc_i32(bits as i8 as i32),
            INT16 => enc_i32(bits as i16 as i32),
            _ => unreachable!(),
        };
        Ok(Some(value))
    }

    pub(in super::super) fn write(&self, object: &mut [u64], value: u64) -> Result<(), String> {
        let bits = self.encode(value)?;
        self.store_bits(object, bits);
        Ok(())
    }

    pub(super) fn clear(&self, object: &mut [u64]) -> Result<(), String> {
        let bits = match self.repr {
            BOXED | CELL | CELL32 => 0,
            _ => self
                .markers()
                .ok_or("This AOT field cannot encode an absent value.")?[0],
        };
        self.store_bits(object, bits);
        Ok(())
    }

    fn store_bits(&self, object: &mut [u64], bits: u64) {
        let slot = &mut object[self.offset / 8];
        let shift = self.offset % 8 * 8;
        *slot = (*slot & !(self.mask << shift)) | ((bits & self.mask) << shift);
    }

    fn encode(&self, value: u64) -> Result<u64, String> {
        if let Some([absent, undefined, null]) = self.markers() {
            match value {
                0 => return Ok(absent),
                UNDEF => return Ok(undefined),
                NULL => return Ok(null),
                _ => {}
            }
        }
        let invalid = || format!("Value does not fit AOT field representation {}.", self.repr);
        let integer = |lo: i64, hi: i64| {
            let n = dec_f64(value)?;
            let i = n as i64;
            (i as f64 == n && (lo..=hi).contains(&i) && n.to_bits() != (-0.0f64).to_bits())
                .then_some(i as u64)
        };
        match self.repr {
            BOXED => Some(value),
            CELL => is_cell(value).then_some(value),
            CELL32 | OPTIONAL_CELL32 | DEFERRED => Some(u64::from(encode_cell(value)?)),
            BOOLEAN => matches!(value, TRUE | FALSE).then_some(u64::from(value == TRUE)),
            OPTIONAL_BOOLEAN => matches!(value, TRUE | FALSE).then_some(value),
            INT32 => integer(i32::MIN.into(), i32::MAX.into()),
            OPTIONAL_INT32 => integer(MIN_INT32, i32::MAX.into()),
            UINT32 => integer(0, u32::MAX.into()),
            INT64 | OPTIONAL_INT64 => integer(-MAX_INTEGER, MAX_INTEGER),
            DOUBLE | OPTIONAL_DOUBLE => dec_f64(value).map(|v| number(v).to_bits()),
            FLOAT => dec_f64(value).and_then(|v| {
                let f = number(v) as f32;
                (v.is_nan() || f64::from(f) == v).then_some(f.to_bits().into())
            }),
            UINT8 => integer(0, u8::MAX.into()),
            INT8 => integer(i8::MIN.into(), i8::MAX.into()),
            UINT16 => integer(0, u16::MAX.into()),
            INT16 => integer(i16::MIN.into(), i16::MAX.into()),
            _ => unreachable!(),
        }
        .ok_or_else(invalid)
    }
}

// OptionalDouble reserves NaN payloads for its three markers.
fn number(n: f64) -> f64 {
    if n.is_nan() {
        f64::NAN.copysign(n)
    } else {
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{entry::tests::fixture, Value};

    fn slot(repr: u8, offset: u8) -> Slot {
        let mut field = [0; 12];
        field[8] = offset;
        field[11] = repr;
        Slot::parse(&field, 4).unwrap()
    }

    #[test]
    fn compressed_cells_and_booleans_share_a_word() {
        let mut object = Words::new(4);
        object.narrow_fields(vec![28]);
        let child = Words::new(3);
        let flag = slot(OPTIONAL_BOOLEAN, 24);
        let reference = slot(CELL32, 28);
        assert_eq!(flag.read(&object).unwrap(), None);
        reference.write(&mut object, child.address()).unwrap();
        for value in [TRUE, FALSE, NULL, UNDEF] {
            flag.write(&mut object, value).unwrap();
            assert_eq!(flag.read(&object).unwrap(), Some(value));
            assert_eq!(reference.read(&object).unwrap(), Some(child.address()));
            assert_eq!(object.narrow_edges().collect::<Vec<_>>(), [child.address()]);
        }
        assert!(reference.write(&mut object, NULL).is_err());
        reference.clear(&mut object).unwrap();
        assert!(reference.absent(&object));
        assert!(object.narrow_edges().next().is_none());
        assert_eq!(flag.read(&object).unwrap(), Some(UNDEF));
        let optional = slot(OPTIONAL_CELL32, 28);
        for value in [UNDEF, NULL] {
            optional.write(&mut object, value).unwrap();
            assert_eq!(optional.read(&object).unwrap(), Some(value));
            assert!(object.narrow_edges().next().is_none());
            assert_eq!(flag.read(&object).unwrap(), Some(UNDEF));
        }
    }

    #[test]
    fn packed_numbers_keep_markers_and_reject_lossy_stores() {
        let mut object = [0; 4];
        for repr in [OPTIONAL_INT32, OPTIONAL_INT64, OPTIONAL_DOUBLE] {
            let field = slot(repr, 16);
            for value in [NULL, UNDEF, enc_i32(-17), enc_i32(0)] {
                field.write(&mut object, value).unwrap();
                assert_eq!(field.read(&object).unwrap(), Some(value));
            }
            field.write(&mut object, 0).unwrap();
            assert_eq!(field.read(&object).unwrap(), None);
            field.write(&mut object, UNDEF).unwrap();
            field.clear(&mut object).unwrap();
            assert_eq!(field.read(&object).unwrap(), None);
        }
        let signed = slot(INT32, 16);
        let unsigned = slot(UINT32, 20);
        signed.write(&mut object, enc_i32(i32::MIN + 1)).unwrap();
        assert!(signed.needs_key_order(&object));
        signed.write(&mut object, enc_i32(i32::MIN)).unwrap();
        assert!(!signed.needs_key_order(&object));
        let max = enc_f64(f64::from(u32::MAX));
        unsigned.write(&mut object, max).unwrap();
        assert!(unsigned.write(&mut object, enc_i32(-1)).is_err());
        assert!(signed.write(&mut object, enc_f64(0.5)).is_err());
        assert_eq!(signed.read(&object).unwrap(), Some(enc_i32(i32::MIN)));
        assert_eq!(unsigned.read(&object).unwrap(), Some(max));
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn captured_record_traces_its_compressed_child() {
        fixture(
            "(x:unknown,y:unknown) {
                const state = {tag:{value:x}, done:x !== undefined, saved:y};
                return () => state.done ? state.tag.value : state.saved;
            }",
            |m, f| {
                let text = m.string("kept by tag").unwrap();
                let bits = text.bits;
                // SAFETY: the returned closure owns the record and reads its nested value.
                let read = unsafe { m.call(f, &[text, Value::NULL]) }.unwrap();
                m.collect(true);
                assert!(m.vm.native_cell(bits).is_some());
                // SAFETY: the zero-argument closure and its captures belong to this image.
                assert_eq!(unsafe { m.call(&read, &[]) }.unwrap().bits, bits);
                drop(read);
                m.collect(true);
                assert!(m.vm.native_cell(bits).is_none());
            },
        );
    }
}
