use super::super::{arrays, objects, regexp, Calls, Header, Instance, NativeCell};
use crate::aot::abi::{class, js, ty};
use crate::aot::cell::Words;
use redjs::webapi::util::{dec_f64, enc_i32};

const STRING_PROTO: u32 = js::STRING_ITERATOR_PROTOTYPE;
const MATCH_PROTO: u32 = js::REG_EXP_STRING_ITERATOR_PROTOTYPE;
pub(in crate::aot::entry) const STRING_NEXT: u32 = js::STRING_ITERATOR_PROTO_NEXT;
pub(in crate::aot::entry) const MATCH_NEXT: u32 = js::REG_EXP_STRING_ITERATOR_PROTO_NEXT;

impl Instance<'_> {
    pub(in crate::aot::entry) fn bind_string_iterators(&mut self) -> Result<(), String> {
        let next = self.native_function(false, crate::engine::U)?;
        let id = js::COMPILER_HELPERS_NEXT_OF_STEPS_OVER_TEXT;
        self.bindings.intrinsics.insert(id, next);
        self.bindings.handlers.insert(id, next_over_text);
        for (prototype, next, tag_id, name) in [
            (
                STRING_PROTO,
                STRING_NEXT,
                js::STRING_ITERATOR_PROTO_SYMBOL_TO_STRING_TAG,
                "String Iterator",
            ),
            (
                MATCH_PROTO,
                MATCH_NEXT,
                js::REG_EXP_STRING_ITERATOR_PROTO_SYMBOL_TO_STRING_TAG,
                "RegExp String Iterator",
            ),
        ] {
            let object = self.object(&[])?;
            let parent = self.bindings.intrinsics[&arrays::ITERATOR_PROTOTYPE].bits;
            self.vm.native_cells.prototypes.insert(object.bits, parent);
            self.bindings.intrinsics.insert(prototype, object);
            let f = self.native_function(false, crate::engine::U)?;
            self.bindings.intrinsics.insert(next, f);
            self.member(prototype, "next", next)?;
            let tag = self.string(name)?;
            self.bindings.intrinsics.insert(tag_id, tag);
            self.iterator_symbol(prototype, js::SYMBOL_TO_STRING_TAG, tag_id, 4)?;
        }
        Ok(())
    }
}

// Generic for-of compares the cached next method with this private prelude function.
fn next_over_text(c: &mut Calls<'_>, _: u32, receiver: u64, _: &[u64]) -> Result<u64, String> {
    let text = c.layout.key(&c.image, "steppedText")?;
    let pos = c.layout.key(&c.image, "nextPosition")?;
    let input = objects::get(c, receiver, text)?;
    let at = objects::get(c, receiver, pos)?.and_then(dec_f64);
    let (Some(input), Some(at)) = (input, at) else {
        return arrays::iterator_result(c, None);
    };
    let index = at as usize;
    if !matches!(c.vm.native_cell(input), Some(NativeCell::String(s)) if index < s.len() as usize) {
        return arrays::iterator_result(c, None);
    }
    let end = advance(c, input, index, true)? as i32;
    objects::store(c, receiver, pos, enc_i32(end))?;
    let value = super::part(c, input, index as i32, end)?;
    arrays::iterator_result(c, Some(value))
}

fn iterator(c: &mut Calls<'_>, prototype: u32, kind: u8, fields: &[u64]) -> Result<u64, String> {
    let class = if prototype == STRING_PROTO {
        class::STRING_ITERATOR
    } else {
        class::REG_EXP_STRING_ITERATOR
    };
    let header = c.layout.object(Some(class), vec![], &[])?[0];
    let mut words = Words::new(fields.len() + 2);
    words[0] = Header::with_kind(header, kind);
    words[2..].copy_from_slice(fields);
    let bits = c.vm.alloc_native(NativeCell::Object(words))?.bits;
    c.vm.native_cells
        .prototypes
        .insert(bits, c.bindings.intrinsics[&prototype].bits);
    Ok(bits)
}

pub(in crate::aot::entry) fn string_iterator(c: &mut Calls<'_>, input: u64) -> Result<u64, String> {
    iterator(
        c,
        STRING_PROTO,
        ty::JS_STRING_ITERATOR,
        &[enc_i32(0), input],
    )
}

pub(in crate::aot::entry) fn match_iterator(
    c: &mut Calls<'_>,
    regex: u64,
    input: u64,
    global: bool,
    unicode: bool,
) -> Result<u64, String> {
    let flags = i32::from(global) | (i32::from(unicode) << 1);
    iterator(
        c,
        MATCH_PROTO,
        ty::JS_REG_EXP_STRING_ITERATOR,
        &[regex, input, enc_i32(flags)],
    )
}

pub(in crate::aot::entry) fn advance(
    c: &Calls<'_>,
    input: u64,
    index: usize,
    unicode: bool,
) -> Result<usize, String> {
    let Some(NativeCell::String(s)) = c.vm.native_cell(input) else {
        return Err("String iterator requires a string.".into());
    };
    let pair = unicode
        && matches!(s.unit(index), Some(0xd800..=0xdbff))
        && matches!(s.unit(index + 1), Some(0xdc00..=0xdfff));
    Ok(index + 1 + usize::from(pair))
}

pub(super) fn step(c: &mut Calls<'_>, id: u32, receiver: u64) -> Result<Option<u64>, String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell(receiver) else {
        return Err("Expected a string iterator receiver.".into());
    };
    match (id, Header::kind(o[0]), o.len()) {
        (STRING_NEXT, ty::JS_STRING_ITERATOR, 4) => {
            let (index, input) = (o[2] as i32, o[3]);
            if index < 0 {
                return Ok(None);
            }
            let Some(NativeCell::String(s)) = c.vm.native_cell(input) else {
                return Err("Invalid string iterator.".into());
            };
            let end = if (index as u32) < s.len() {
                advance(c, input, index as usize, true)? as i32
            } else {
                -1
            };
            let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(receiver) else {
                unreachable!()
            };
            o[2] = enc_i32(end);
            if end < 0 {
                o[3] = redjs::webapi::util::UNDEF;
                return Ok(None);
            }
            super::part(c, input, index, end).map(Some)
        }
        (MATCH_NEXT, ty::JS_REG_EXP_STRING_ITERATOR, 5) => {
            let (regex, input, flags) = (o[2], o[3], o[4] as i32);
            if flags & 4 != 0 {
                return Ok(None);
            }
            let result = regexp::next_match(c, regex, input, flags)?;
            if result.is_none() || flags & 1 == 0 {
                let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(receiver) else {
                    unreachable!()
                };
                o[4] = enc_i32(flags | 4);
            }
            Ok(result)
        }
        _ => Err("Expected a matching string iterator receiver.".into()),
    }
}

pub(in crate::aot::entry) fn next(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
) -> Result<u64, String> {
    let value = step(c, id, receiver)?;
    arrays::iterator_result(c, value)
}
