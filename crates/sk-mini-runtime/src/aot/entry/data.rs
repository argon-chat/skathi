use super::{
    collections, objects, operations::calls, Array, Calls, NativeCell, OperationResult,
    RuntimeTable, UNDEF,
};
#[cfg(test)]
use crate::aot::abi::op;
use crate::aot::{array::Kind, wide, word, PROGRAM_TABLES};
use redjs::webapi::util::{enc_f64, is_cell};

const DATA: usize = 57;
const REQUESTS: usize = 58;
const INVALID: &str = "Invalid AOT data literal.";

fn value(c: &mut Calls<'_>, data: &[u8], bits: u64, depth: usize) -> Result<u64, String> {
    if !is_cell(bits) {
        return Ok(bits);
    }
    let operand = u32::try_from((bits >> 3).checked_sub(1).ok_or(INVALID)?).map_err(|_| INVALID)?;
    match bits & 7 {
        0 => c.string_constant(operand),
        1 => super::bigint::constant(c, operand),
        4 => node(c, data, operand, depth + 1),
        _ => Err(INVALID.into()),
    }
}

fn narrow_word(raw: u32) -> Result<Option<u64>, String> {
    let Some(encoded) = raw.checked_sub(objects::MIN_CELL) else {
        return Ok(None);
    };
    // NarrowDataWord uses two kind bits. DataWord uses three tag bits and a biased index.
    let tag = match encoded & 3 {
        1 => 0,
        2 => 1,
        3 => 4,
        _ => return Err(INVALID.into()),
    };
    Ok(Some(((u64::from(encoded >> 2) + 1) << 3) | tag))
}

fn object_body(
    c: &mut Calls<'_>,
    data: &[u8],
    allocation: u32,
    body: &[u8],
    depth: usize,
) -> Result<u64, String> {
    let address = objects::allocate(c, allocation)?;
    let Some(NativeCell::Object(o)) = c.vm.native_cell(address) else {
        return Err(INVALID.into());
    };
    if o.len() < 2 || body.len() / 8 > o.len() - 2 {
        return Err(INVALID.into());
    }
    let layout = objects::layout(&c.image, objects::shape(o))?;
    let mut fields = body
        .as_chunks::<8>()
        .0
        .iter()
        .map(|b| u64::from_le_bytes(*b))
        .collect::<Vec<_>>();
    // Only the layout's reference slots contain DataWords. Other words are copied verbatim.
    let program = c.image.section(PROGRAM_TABLES).unwrap();
    let (wide_refs, narrow_refs) = objects::references(program, layout)?;
    for at in wide_refs.chunks_exact(4) {
        let byte = word(at, 0) as usize;
        if byte < 16 || !byte.is_multiple_of(8) {
            return Err(INVALID.into());
        }
        let slot = fields.get_mut(byte / 8 - 2).ok_or(INVALID)?;
        *slot = value(c, data, *slot, depth)?;
    }
    for at in narrow_refs.chunks_exact(4) {
        let byte = word(at, 0) as usize;
        if byte < 16 || !byte.is_multiple_of(4) {
            return Err(INVALID.into());
        }
        let slot = fields.get_mut(byte / 8 - 2).ok_or(INVALID)?;
        let shift = byte % 8 * 8;
        if let Some(bits) = narrow_word((*slot >> shift) as u32)? {
            let raw = objects::encode_cell(value(c, data, bits, depth)?)?;
            *slot = (*slot & !(u64::from(u32::MAX) << shift)) | (u64::from(raw) << shift);
        }
    }
    let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(address) else {
        return Err(INVALID.into());
    };
    o[2..2 + fields.len()].copy_from_slice(&fields);
    Ok(address)
}

fn other_members<'a>(
    data: &'a [u8],
    tail: &[u8],
    fields: usize,
) -> Result<(&'a [u8], &'a [u8]), String> {
    // Four u16 field indices fit in a word. The next word is a tagged link to OtherMembers.
    let at = fields.div_ceil(4) * 8;
    let link = wide(tail.get(at..at + 8).ok_or(INVALID)?, 0);
    if link & 7 != 4 {
        return Err(INVALID.into());
    }
    let first = u32::try_from((link >> 3).checked_sub(1).ok_or(INVALID)?).map_err(|_| INVALID)?;
    let header = data
        .get(first as usize * 8..)
        .filter(|d| first != 0 && d.len() >= 8 && word(d, 4) & 7 == 3)
        .ok_or(INVALID)?;
    let count = word(header, 0) as usize;
    let end = 8 + count * 8;
    Ok((
        header.get(8..end).ok_or(INVALID)?,
        header.get(end..end + count * 4).ok_or(INVALID)?,
    ))
}

fn node(c: &mut Calls<'_>, data: &[u8], first: u32, depth: usize) -> Result<u64, String> {
    if first == 0 || depth > 64 {
        return Err(INVALID.into());
    }
    let header = data
        .get(first as usize * 8..)
        .filter(|d| d.len() >= 8)
        .ok_or(INVALID)?;
    let count = word(header, 0) as usize;
    let kind = word(header, 4) & 7;
    let operand = word(header, 4) >> 3;
    let start = if kind == 0 { 16 } else { 8 };
    let payload = header.get(start..start + count * 8).ok_or(INVALID)?;
    let tail = &header[start + count * 8..];
    if kind == 4 {
        return object_body(c, data, operand, payload, depth);
    }
    let mut values = Vec::with_capacity(count);
    for raw in payload.chunks_exact(8) {
        let bits = wide(raw, 0);
        let decoded = if kind == 0 && operand & 255 == Kind::Double as u32 {
            let n = f64::from_bits(bits);
            if n.is_nan() {
                0
            } else {
                enc_f64(n)
            }
        } else {
            value(c, data, bits, depth)?
        };
        values.push(decoded);
    }
    match kind {
        0 => {
            let array = Array::literal(Kind::decode(operand & 255)?, &values, count | 1)?;
            Ok(c.vm.alloc_native(NativeCell::Array(array))?.bits)
        }
        1 | 2 => {
            let indices = tail.get(..count * 2).ok_or(INVALID)?;
            let object = objects::allocate(c, operand)?;
            for (index, v) in indices.as_chunks::<2>().0.iter().zip(values) {
                objects::set_field(c, object, u16::from_le_bytes(*index), v)?;
            }
            if kind == 2 {
                let (extra, keys) = other_members(data, tail, count)?;
                for (raw, key) in extra.chunks_exact(8).zip(keys.chunks_exact(4)) {
                    let v = value(c, data, wide(raw, 0), depth)?;
                    objects::store(c, object, word(key, 0), v)?;
                }
            }
            Ok(object)
        }
        5 => {
            let keys = tail
                .get(..count * 4)
                .ok_or(INVALID)?
                .chunks_exact(4)
                .map(|p| word(p, 0))
                .collect();
            let object = c.layout.object(None, keys, &values)?;
            Ok(c.vm.alloc_native(NativeCell::Object(object))?.bits)
        }
        _ => Err(format!("Unsupported AOT data node kind {kind}.")),
    }
}

fn request_words(c: &Calls<'_>, request: u32) -> Result<(u32, u32), String> {
    let req = c
        .image
        .records(REQUESTS, 4)?
        .get(request as usize..request as usize + 8)
        .ok_or(INVALID)?;
    Ok((word(req, 0), word(req, 4)))
}

fn build(c: &mut Calls<'_>, request: u32) -> Result<u64, String> {
    let data = c.image.records(DATA, 8)?;
    let (root, offset) = request_words(c, request)?;
    let header = data.chunks_exact(8).nth(root as usize).ok_or(INVALID)?;
    // Shared array data is a copy-on-write backing store. Each evaluation creates a new owner.
    if offset >= u32::MAX - 1 || word(header, 4) & 7 == 0 {
        return node(c, data, root, 0);
    }
    if !offset.is_multiple_of(8) || offset as usize / 8 >= c.layout.statics.len() {
        return Err(INVALID.into());
    }
    let slot = c.layout.statics.start + offset as usize / 8;
    let cached = c.layout.words[slot];
    if cached != 0 {
        return c
            .vm
            .native_cell(cached)
            .map(|_| cached)
            .ok_or_else(|| INVALID.into());
    }
    let result = node(c, data, root, 0)?;
    c.layout.words[slot] = result;
    Ok(result)
}

fn collection(c: &mut Calls<'_>, request: u32, map: bool) -> Result<u64, String> {
    let (offset, elements) = request_words(c, request)?;
    let data = c.image.records(DATA, 8)?;
    if offset != 0 {
        let table = c
            .image
            .section(PROGRAM_TABLES)
            .and_then(|p| p.get(offset as usize..))
            .filter(|t| t.len() >= 24)
            .ok_or(INVALID)?;
        let count = word(table, 8) as usize;
        if count != word(table, 12) as usize
            || count != word(table, 16) as usize
            || table[21] > 25
            || table[22] != u8::from(map)
        {
            return Err(INVALID.into());
        }
        // The serialized index uses the compiler's hashes. Rebuild it with the VM's
        // hashes from the string constants following the column of text IDs.
        let start = 24 + (2usize << table[21]) + count * 4;
        let end = start + count * 4;
        let keys = table.get(start..end).ok_or(INVALID)?;
        let values = table
            .get(end..end + usize::from(map) * count * 8)
            .ok_or(INVALID)?;
        let mut pairs = Vec::with_capacity(count);
        for (i, key) in keys.chunks_exact(4).enumerate() {
            let k = c.string_constant(word(key, 0))?;
            let v = if map {
                value(c, data, wide(values, i * 8), 0)?
            } else {
                k
            };
            pairs.push((k, v));
        }
        return collections::from_data(c, map, None, pairs);
    }

    let root = node(c, data, elements, 0)?;
    let Some(NativeCell::Array(entries)) = c.vm.native_cell(root) else {
        return Err(INVALID.into());
    };
    let mut pairs = Vec::with_capacity(entries.len());
    let element = |v| if v == 0 { UNDEF } else { v };
    for item in entries.elements() {
        if map {
            let Some(NativeCell::Array(pair)) = c.vm.native_cell(item) else {
                return Err(INVALID.into());
            };
            if pair.len() != 2 {
                return Err(INVALID.into());
            }
            let mut fields = pair.elements().map(element);
            pairs.push((fields.next().unwrap(), fields.next().unwrap()));
        } else {
            pairs.push((element(item), element(item)));
        }
    }
    collections::from_data(c, map, Some(root), pairs)
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn collection_from_data<const MAP: bool>(
    instance: *const *const RuntimeTable,
    request: u32,
) -> OperationResult {
    // SAFETY: the stub supplies a request offset in this instance's immutable image.
    let c = unsafe { calls(instance) };
    OperationResult {
        value: collection(c, request, MAP).unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn new_from_data(
    instance: *const *const RuntimeTable,
    request: u32,
) -> OperationResult {
    // SAFETY: the stub supplies a request offset in this instance's immutable image.
    let c = unsafe { calls(instance) };
    OperationResult {
        value: build(c, request).unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{tests::fixture, Instance, Value};
    use super::*;

    #[test]
    fn narrow_data_words_preserve_markers_and_widen_indices() {
        let min = objects::MIN_CELL;
        for marker in [0, 1, 2, 10] {
            assert_eq!(narrow_word(marker).unwrap(), None);
        }
        assert_eq!(narrow_word(min + 1).unwrap(), Some(8));
        assert_eq!(narrow_word(min + 6).unwrap(), Some(17));
        assert_eq!(narrow_word(min + 11).unwrap(), Some(28));
        assert!(narrow_word(min).is_err());
    }

    #[test]
    fn other_members_link_follows_the_padded_field_indices() {
        let mut data = [0; 32];
        data[8] = 1;
        data[12] = 3;
        data[16] = 10;
        data[24] = 45;
        for count in [0usize, 1, 4, 5] {
            let mut tail = vec![0; count.div_ceil(4) * 8];
            tail.extend_from_slice(&0x14u64.to_le_bytes());
            let (values, keys) = other_members(&data, &tail, count).unwrap();
            assert_eq!(wide(values, 0), 10);
            assert_eq!(word(keys, 0), 45);
            assert!(other_members(&data[..25], &tail, count).is_err());
            tail.pop();
            assert!(other_members(&data, &tail, count).is_err());
        }
        data[12] = 2;
        assert!(other_members(&data, &0x14u64.to_le_bytes(), 0).is_err());
    }

    fn data_fixture(literal: &str, verify: impl FnOnce(&mut Instance<'_>, &Value, Value)) {
        let source = format!(
            "(o:Record<string,unknown>|null,key:string){{ if(o!==null) return o[key]; return {literal};}}"
        );
        fixture(&source, |m, f| {
            assert!(m.image.uses(op::NEW_FROM_DATA));
            let empty = m.string("").unwrap();
            // SAFETY: null selects the constant graph and a string fills the unused key argument.
            let value = unsafe { m.call(f, &[Value::NULL, empty]) }.unwrap();
            m.collect(true);
            verify(m, f, value);
        });
    }

    fn property(m: &mut Instance<'_>, f: &Value, object: &Value, name: &str) -> Value {
        let key = m.string(name).unwrap();
        // SAFETY: the other branch of the same probe reads a property from a rooted record.
        unsafe { m.call(f, &[object.clone(), key]) }.unwrap()
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn constant_record_keeps_inline_and_extra_members_after_gc() {
        let entries = (0..28)
            .map(|i| format!(r#"{i}:"text{i}""#))
            .collect::<Vec<_>>()
            .join(",");
        data_fixture(&format!("{{fixed:7,{entries}}}"), |m, f, result| {
            assert_eq!(property(m, f, &result, "fixed").as_number(), Some(7.));
            for i in 0..28 {
                let text = property(m, f, &result, &i.to_string());
                assert_eq!(m.text(&text).unwrap(), format!("text{i}"));
            }
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn image_collections_lookup_distinct_equal_strings() {
        fixture(
            r#"(key:string) {
            const s = new Set(["one","two","three","one","four","five","six","seven","eight","nine","ten"]);
            const m = new Map([["one","old"],["two","second"],["one","new"]]);
            return s.has(key) && s.size === 10 && m.size === 2 ? m.get(key) : null;
        }"#,
            |m, f| {
                assert!(m.image.uses(op::NEW_SET_FROM_DATA) && m.image.uses(op::NEW_MAP_FROM_DATA));
                for (key, expected) in [("one", "new"), ("two", "second")] {
                    let key = m.string(key).unwrap();
                    // SAFETY: the probe reads two fresh tables with a rooted string key.
                    let got = unsafe { m.call(f, &[key]) }.unwrap();
                    assert_eq!(m.text(&got).unwrap(), expected);
                    m.collect(true);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn collection_arrays_keep_last_value_and_normalize_keys() {
        fixture(
            "(key:number) {
            const s = new Set([10,9,8,7,6,5,4,3,2,1,0,-0,1.5]);
            const m = new Map([[10,1],[9,2],[4,3],[2,4],[1,5],[0,6],[-0,7],[1.5,8]]);
            return s.has(key) && s.size === 12 && m.size === 7 ? m.get(key) : null;
        }",
            |m, f| {
                assert!(m.image.uses(op::NEW_SET_FROM_DATA) && m.image.uses(op::NEW_MAP_FROM_DATA));
                for (key, expected) in [(0., 7.), (1.5, 8.), (9., 2.)] {
                    // SAFETY: the probe looks up a boxed number in its two literal collections.
                    let got = unsafe { m.call(f, &[Value::number(key)]) }.unwrap();
                    assert_eq!(got.as_number(), Some(expected));
                    m.collect(true);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn constant_records_decode_data_references_before_collection() {
        let rows = (0..15)
            .map(|i| format!(r#"{{id:{i},text:"record{i}"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        data_fixture(&format!("[{rows}]"), |m, f, result| {
            let Some(NativeCell::Array(a)) = m.vm.native_cell(result.bits) else {
                panic!("Expected an array of records");
            };
            assert_eq!(a.len(), 15);
            for i in 0..15 {
                let record = property(m, f, &result, &i.to_string());
                assert_eq!(property(m, f, &record, "id").as_number(), Some(i as f64));
                let text = property(m, f, &record, "text");
                assert_eq!(m.text(&text).unwrap(), format!("record{i}"));
            }
        });
    }
}
