use super::super::{arrays, Calls, Header, Instance, NativeCell};
use crate::aot::abi::{class, js, ty};
use crate::aot::cell::Words;
use redjs::webapi::util::enc_i32;

const STRING_PROTO: u32 = js::STRING_ITERATOR_PROTOTYPE;
pub(in crate::aot::entry) const STRING_NEXT: u32 = js::STRING_ITERATOR_PROTO_NEXT;

impl Instance<'_> {
    pub(in crate::aot::entry) fn bind_string_iterators(&mut self) -> Result<(), String> {
        let object = self.object(&[])?;
        let parent = self.bindings.intrinsics[&arrays::ITERATOR_PROTOTYPE].bits;
        self.vm.native_cells.prototypes.insert(object.bits, parent);
        self.bindings.intrinsics.insert(STRING_PROTO, object);
        let f = self.native_function(false, crate::engine::U)?;
        self.bindings.intrinsics.insert(STRING_NEXT, f);
        self.member(STRING_PROTO, "next", STRING_NEXT)?;
        let tag = self.string("String Iterator")?;
        let tag_id = js::STRING_ITERATOR_PROTO_SYMBOL_TO_STRING_TAG;
        self.bindings.intrinsics.insert(tag_id, tag);
        self.iterator_symbol(STRING_PROTO, js::SYMBOL_TO_STRING_TAG, tag_id, 4)
    }
}

pub(in crate::aot::entry) fn string_iterator(c: &mut Calls<'_>, input: u64) -> Result<u64, String> {
    let header = c.layout.object(Some(class::STRING_ITERATOR), vec![], &[])?[0];
    let mut words = Words::new(4);
    words[0] = Header::with_kind(header, ty::JS_STRING_ITERATOR);
    words[2] = enc_i32(0);
    words[3] = input;
    let bits = c.vm.alloc_native(NativeCell::Object(words))?.bits;
    c.vm.native_cells
        .prototypes
        .insert(bits, c.bindings.intrinsics[&STRING_PROTO].bits);
    Ok(bits)
}

fn step(c: &mut Calls<'_>, id: u32, receiver: u64) -> Result<Option<u64>, String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell(receiver) else {
        return Err("Expected a string iterator receiver.".into());
    };
    if id != STRING_NEXT || Header::kind(o[0]) != ty::JS_STRING_ITERATOR || o.len() != 4 {
        return Err("Expected a matching string iterator receiver.".into());
    }
    let (index, input) = (o[2] as i32, o[3]);
    if index < 0 {
        return Ok(None);
    }
    let Some(NativeCell::String(s)) = c.vm.native_cell(input) else {
        return Err("Invalid string iterator.".into());
    };
    let end = if (index as u32) < s.len() {
        let pair = matches!(s.unit(index as usize), Some(0xd800..=0xdbff))
            && matches!(s.unit(index as usize + 1), Some(0xdc00..=0xdfff));
        index + 1 + i32::from(pair)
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

pub(in crate::aot::entry) fn next(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
) -> Result<u64, String> {
    let value = step(c, id, receiver)?;
    arrays::iterator_result(c, value)
}
