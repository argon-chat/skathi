use super::{
    enumeration, holder, numbers, objects, Array, Calls, NativeCell, MAX_NESTING, OBJECT_PROTOTYPE,
    UNDEF,
};
use crate::aot::entry::{descriptors, keyed, strings};
use redjs::webapi::util::{enc_f64, FALSE, NULL, TRUE};
use serde_json::value::RawValue;
use std::collections::HashMap;

type Sources<'a> = HashMap<(u64, u32), (u64, &'a [u16])>;

pub(super) fn parse(c: &mut Calls<'_>, units: &[u16], reviver: u64) -> Result<u64, String> {
    // Validate syntax once. Decoding the original UTF-16 keeps lone surrogates and
    // exact source text for the reviver, including numbers outside the f64 range.
    let text = String::from_utf16_lossy(units);
    if let Err(e) = serde_json::from_str::<&RawValue>(&text) {
        let message = format!("Invalid JSON input: {e}");
        super::super::errors::raise(c, crate::aot::abi::builtin::SyntaxError.id, &message);
        return Err(message);
    }
    let mut reader = Reader {
        rest: units,
        sources: c.callable(reviver).then(HashMap::new),
    };
    let root = if reader.sources.is_some() {
        holder(c, UNDEF)?
    } else {
        UNDEF
    };
    let key = c.layout.intern(&c.image, "")?;
    let value = reader.value(c, root, key, 0)?;
    let Some(sources) = reader.sources else {
        return Ok(value);
    };
    objects::store(c, root, key, value)?;
    revive(c, reviver, &sources, root, "", 0)
}

struct Reader<'a> {
    rest: &'a [u16],
    sources: Option<Sources<'a>>,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.rest.first().and_then(|&ch| ch.try_into().ok())
    }

    fn take(&mut self, byte: u8) -> bool {
        if self.peek() != Some(byte) {
            return false;
        }
        self.rest = &self.rest[1..];
        true
    }

    fn whitespace(&mut self) {
        while self.peek().is_some_and(|b| b.is_ascii_whitespace()) {
            self.rest = &self.rest[1..];
        }
    }

    fn string(&mut self) -> Result<Vec<u16>, String> {
        let error = "Invalid JSON string.";
        if !self.take(b'"') {
            return Err(error.into());
        }
        let mut units = Vec::new();
        while let Some((&ch, tail)) = self.rest.split_first() {
            self.rest = tail;
            if ch == b'"' as u16 {
                return Ok(units);
            }
            if ch != b'\\' as u16 {
                units.push(ch);
                continue;
            }
            let (&escaped, tail) = self.rest.split_first().ok_or(error)?;
            self.rest = tail;
            units.push(match escaped as u8 {
                b'b' => b'\x08' as u16,
                b'f' => b'\x0c' as u16,
                b'n' => b'\n' as u16,
                b'r' => b'\r' as u16,
                b't' => b'\t' as u16,
                b'u' => {
                    let digits = self.rest.get(..4).ok_or(error)?;
                    self.rest = &self.rest[4..];
                    digits.iter().try_fold(0u16, |n, &ch| {
                        let digit = char::from(ch as u8).to_digit(16).ok_or(error)?;
                        Ok::<_, &str>((n << 4) | digit as u16)
                    })?
                }
                _ => escaped,
            });
        }
        Err(error.into())
    }

    fn value(
        &mut self,
        c: &mut Calls<'_>,
        parent: u64,
        key: u32,
        depth: usize,
    ) -> Result<u64, String> {
        if depth > MAX_NESTING {
            return Err(format!("JSON.parse nesting exceeds {MAX_NESTING} levels."));
        }
        self.whitespace();
        let start = self.rest;
        if self.take(b'{') {
            let object = c.new_object(c.bindings.intrinsics[&OBJECT_PROTOTYPE].bits)?;
            self.whitespace();
            while !self.take(b'}') {
                let name = String::from_utf16(&self.string()?)
                    .map_err(|_| "Unpaired surrogate in an AOT property name.")?;
                let key = c.layout.intern(&c.image, &name)?;
                if let Some(sources) = &mut self.sources {
                    sources.remove(&(object, key));
                }
                self.whitespace();
                if !self.take(b':') {
                    return Err("Expected ':' after a JSON property name.".into());
                }
                let value = self.value(c, object, key, depth + 1)?;
                objects::store(c, object, key, value)?;
                self.whitespace();
                self.take(b',');
                self.whitespace();
            }
            return Ok(object);
        }
        if self.take(b'[') {
            let array = c.vm.alloc_native(NativeCell::Array(Array::new(&[])?))?.bits;
            self.whitespace();
            let mut index = 0;
            while !self.take(b']') {
                let key = if self.sources.is_some() {
                    c.layout.intern(&c.image, &index.to_string())?
                } else {
                    0
                };
                let value = self.value(c, array, key, depth + 1)?;
                keyed::set_index(c, array, index, value)?;
                index += 1;
                self.whitespace();
                self.take(b',');
                self.whitespace();
            }
            return Ok(array);
        }
        let value = if self.peek() == Some(b'"') {
            strings::emit(c, self.string()?)?
        } else {
            let len = self.rest.iter()
                .take_while(|&&ch| matches!(ch as u8, b'a'..=b'z' | b'0'..=b'9' | b'+' | b'-' | b'.' | b'E'))
                .count();
            let (literal, tail) = self.rest.split_at(len);
            self.rest = tail;
            match String::from_utf16_lossy(literal).as_str() {
                "true" => TRUE,
                "false" => FALSE,
                "null" => NULL,
                number => enc_f64(number.parse().map_err(|_| "Invalid JSON number.")?),
            }
        };
        if let Some(sources) = &mut self.sources {
            sources.insert(
                (parent, key),
                (value, &start[..start.len() - self.rest.len()]),
            );
        }
        Ok(value)
    }
}

fn revive(
    c: &mut Calls<'_>,
    reviver: u64,
    sources: &Sources<'_>,
    parent: u64,
    name: &str,
    depth: usize,
) -> Result<u64, String> {
    if depth > MAX_NESTING {
        return Err(format!(
            "JSON.parse reviver nesting exceeds {MAX_NESTING} levels."
        ));
    }
    let key = c.layout.intern(&c.image, name)?;
    let value = objects::get(c, parent, key)?.unwrap_or(UNDEF);
    let context = c.new_object(c.bindings.intrinsics[&OBJECT_PROTOTYPE].bits)?;
    if numbers::is_object(c, value) {
        let visit = |c: &mut Calls<'_>, name: &str| -> Result<(), String> {
            let result = revive(c, reviver, sources, value, name, depth + 1)?;
            let child = c.layout.intern(&c.image, name)?;
            if result == UNDEF {
                objects::delete(c, value, child, false)?;
            } else if descriptors::configurable(c, value, child)
                && (descriptors::extensible(c, value) || objects::own(c, value, child)?.is_some())
            {
                descriptors::define_field(c, value, child, result)?;
            }
            Ok(())
        };
        if let Some(NativeCell::Array(a)) = c.vm.native_cell(value) {
            for i in 0..a.len() {
                visit(c, &i.to_string())?;
            }
        } else {
            for property in enumeration::properties(c, value, false, false)? {
                visit(c, &property.name)?;
            }
        }
    } else if let Some(&(original, source)) = sources.get(&(parent, key))
        && c.equal(original, value, true)
    {
        let key = c.layout.intern(&c.image, "source")?;
        let source = strings::emit(c, source.to_vec())?;
        objects::store(c, context, key, source)?;
    }
    let name = c.vm.alloc_native(NativeCell::string(name))?;
    c.host_call(reviver, parent, &[name.bits, value, context])
}
