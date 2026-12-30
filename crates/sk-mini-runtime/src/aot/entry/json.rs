use super::{
    arrays::access, boxed, enumeration, intrinsics::OBJECT_PROTOTYPE, numbers, objects,
    operations::calls, proxy, Array, Calls, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT,
    UNDEF,
};
use crate::aot::abi::op;
use redjs::webapi::util::{dec_f64, enc_bool, enc_f64, is_cell, NULL};
use serde_json::{value::RawValue, Value};

mod parse;

const MAX_NESTING: usize = 128;

pub(crate) fn import_json(vm: &mut crate::Vm, value: Value) -> Result<crate::engine::V, String> {
    super::callbacks::with_frame(vm, |c| {
        let bits = import(c, value)?;
        c.vm.host_value(bits)
    })
}

fn import(c: &mut Calls<'_>, value: Value) -> Result<u64, String> {
    Ok(match value {
        Value::Null => NULL,
        Value::Bool(v) => enc_bool(v),
        Value::Number(v) => enc_f64(v.as_f64().ok_or("JSON number is out of range.")?),
        Value::String(s) => c.vm.alloc_native(NativeCell::string(&s))?.bits,
        Value::Array(values) => {
            let mut array = Array::holes(
                crate::aot::array::Kind::Boxed,
                values.len(),
                values.len().max(3),
            )?;
            for (i, item) in values.into_iter().enumerate() {
                array.put(i, import(c, item)?)?;
            }
            c.vm.alloc_native(NativeCell::Array(array))?.bits
        }
        Value::Object(properties) => {
            let object = c.new_object(c.bindings.intrinsics[&OBJECT_PROTOTYPE].bits)?;
            for (name, item) in properties {
                let key = c.layout.intern(&c.image, &name)?;
                let item = import(c, item)?;
                // JSON.parse defines own data properties even for "__proto__".
                objects::store(c, object, key, item)?;
            }
            object
        }
    })
}

fn quote(out: &mut Vec<u16>, units: impl Iterator<Item = u16>) {
    out.push(b'"' as u16);
    for ch in char::decode_utf16(units) {
        let escape = match ch {
            Ok('"') => "\\\"",
            Ok('\\') => "\\\\",
            Ok('\n') => "\\n",
            Ok('\r') => "\\r",
            Ok('\t') => "\\t",
            Ok('\u{8}') => "\\b",
            Ok('\u{c}') => "\\f",
            Ok(c) if c >= ' ' => {
                out.extend_from_slice(c.encode_utf16(&mut [0; 2]));
                continue;
            }
            other => {
                let unit = other.map_or_else(|e| e.unpaired_surrogate(), |c| c as u16);
                out.extend(format!("\\u{unit:04x}").encode_utf16());
                continue;
            }
        };
        out.extend(escape.encode_utf16());
    }
    out.push(b'"' as u16);
}

fn raw_scalar(text: &str) -> bool {
    !text.starts_with(['[', '{'])
        && serde_json::from_str::<&RawValue>(text).is_ok_and(|raw| raw.get() == text)
}

fn holder(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
    let object = c.new_object(c.bindings.intrinsics[&OBJECT_PROTOTYPE].bits)?;
    let key = c.layout.intern(&c.image, "")?;
    objects::store(c, object, key, value)?;
    Ok(object)
}

fn string(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
    let value = numbers::primitive(c, value, "string")?;
    if matches!(c.vm.native_cell(value), Some(NativeCell::String(_))) {
        return Ok(value);
    }
    let units = c.primitive_units(value)?;
    super::strings::emit(c, units)
}

fn property_list(c: &mut Calls<'_>, list: u64) -> Result<Option<Vec<u32>>, String> {
    let target = proxy::checked_target(c, list)?;
    let Some(NativeCell::Array(_)) = c.vm.native_cell(target) else {
        return Ok(None);
    };
    let mut keys = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for index in 0..access::length(c, list)? {
        let item = access::element(c, list, index, false)?;
        let primitive = boxed::primitive(c, item);
        if dec_f64(primitive).is_none()
            && !matches!(c.vm.native_cell(primitive), Some(NativeCell::String(_)))
        {
            continue;
        }
        let text = numbers::primitive(c, item, "string")?;
        let key = c.layout.intern_units(&c.image, &c.primitive_units(text)?)?;
        if seen.insert(key) {
            keys.push(key);
        }
    }
    Ok(Some(keys))
}

fn indent(c: &mut Calls<'_>, space: u64) -> Result<Vec<u16>, String> {
    const MAX_GAP: usize = 10;
    let primitive = boxed::primitive(c, space);
    if dec_f64(primitive).is_some() {
        let width = numbers::coerce(c, space)? as usize;
        return Ok(vec![b' ' as u16; width.min(MAX_GAP)]);
    }
    if matches!(c.vm.native_cell(primitive), Some(NativeCell::String(_))) {
        let text = numbers::primitive(c, space, "string")?;
        let mut units = c.primitive_units(text)?;
        units.truncate(MAX_GAP);
        return Ok(units);
    }
    Ok(Vec::new())
}

pub(super) fn unbox(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
    let primitive = boxed::primitive(c, value);
    if primitive == value {
        return Ok(value);
    }
    match c.vm.native_cell(primitive) {
        Some(NativeCell::Symbol(_)) => Ok(value),
        Some(NativeCell::String(_)) => string(c, value),
        _ if dec_f64(primitive).is_some() => Ok(enc_f64(numbers::coerce(c, value)?)),
        _ => Ok(primitive),
    }
}

struct Writer<'a> {
    replacer: Option<u64>,
    keys: Option<&'a [u32]>,
    gap: Vec<u16>,
    stack: Vec<u64>,
    out: Vec<u16>,
}

impl Writer<'_> {
    fn newline(&mut self, depth: usize) {
        if !self.gap.is_empty() {
            self.out.push(b'\n' as u16);
            for _ in 0..depth {
                self.out.extend_from_slice(&self.gap);
            }
        }
    }

    fn write(
        &mut self,
        c: &mut Calls<'_>,
        parent: u64,
        name: &[u16],
        mut value: u64,
    ) -> Result<bool, String> {
        if is_cell(value)
            && !matches!(
                c.vm.native_cell(value),
                Some(NativeCell::String(_) | NativeCell::Symbol(_))
            )
            && let Some(key) = c.layout.lookup(&c.image, "toJSON")
            && let Some(method) = objects::get(c, value, key)?
            && c.callable(method)
        {
            let key = c.vm.alloc_native(NativeCell::string16(name))?;
            value = c.host_call(method, value, &[key.bits])?;
        }
        if let Some(replacer) = self.replacer {
            let key = c.vm.alloc_native(NativeCell::string16(name))?;
            value = c.host_call(replacer, parent, &[key.bits, value])?;
        }
        value = unbox(c, value)?;
        match c.vm.native_cell(value) {
            Some(NativeCell::BigInt(_)) => {
                return Err(
                    "Cannot serialize a BigInt to JSON. Convert it to a string first.".into(),
                )
            }
            Some(NativeCell::String(text)) => quote(
                &mut self.out,
                (0..text.len() as usize).map(|i| text.unit(i).unwrap()),
            ),
            Some(NativeCell::Symbol(_)) => return Ok(false),
            _ if value == UNDEF || c.callable(value) => return Ok(false),
            _ if dec_f64(value).is_some_and(|n| !n.is_finite()) => {
                self.out.extend("null".encode_utf16())
            }
            None => self.out.extend(c.primitive_units(value)?),
            Some(_) if c.vm.native_cells.raw_json.contains(&value) => {
                let key = c.layout.intern(&c.image, "rawJSON")?;
                let text = objects::own(c, value, key)?.ok_or("Missing raw JSON text.")?;
                self.out.extend(c.primitive_units(text)?);
            }
            Some(_) => {
                if self.stack.len() >= MAX_NESTING {
                    return Err(format!(
                        "JSON.stringify nesting exceeds {MAX_NESTING} levels."
                    ));
                }
                if self.stack.contains(&value) {
                    return Err("Cannot stringify a cyclic object.".into());
                }
                self.stack.push(value);
                let target = proxy::checked_target(c, value)?;
                if let Some(NativeCell::Array(_)) = c.vm.native_cell(target) {
                    self.array(c, value)?;
                } else {
                    self.object(c, value)?;
                }
                self.stack.pop();
            }
        }
        Ok(true)
    }

    fn array(&mut self, c: &mut Calls<'_>, value: u64) -> Result<(), String> {
        let len = access::length(c, value)?;
        self.out.push(b'[' as u16);
        for i in 0..len {
            if i != 0 {
                self.out.push(b',' as u16);
            }
            self.newline(self.stack.len());
            let item = access::element(c, value, i, false)?;
            if !self.write(
                c,
                value,
                &i.to_string().encode_utf16().collect::<Vec<_>>(),
                item,
            )? {
                self.out.extend("null".encode_utf16());
            }
        }
        if len != 0 {
            self.newline(self.stack.len() - 1);
        }
        self.out.push(b']' as u16);
        Ok(())
    }

    fn object(&mut self, c: &mut Calls<'_>, value: u64) -> Result<(), String> {
        self.out.push(b'{' as u16);
        let first = self.out.len();
        // A replacer can delete or redefine a later property. Snapshot names only.
        let own_keys;
        let keys = if let Some(keys) = self.keys {
            keys
        } else {
            own_keys = enumeration::properties(c, value, false, false)?
                .into_iter()
                .map(|p| match p.key {
                    Some(key) => Ok(key),
                    None => c.layout.intern(&c.image, &p.name),
                })
                .collect::<Result<Vec<_>, String>>()?;
            &own_keys
        };
        for &key in keys {
            let name = c
                .layout
                .name_units(&c.image, key)
                .ok_or("Missing JSON property name.")?;
            let item = objects::get(c, value, key)?.unwrap_or(UNDEF);
            let before = self.out.len();
            if before != first {
                self.out.push(b',' as u16);
            }
            self.newline(self.stack.len());
            quote(&mut self.out, name.iter().copied());
            self.out.push(b':' as u16);
            if !self.gap.is_empty() {
                self.out.push(b' ' as u16);
            }
            if !self.write(c, value, &name, item)? {
                self.out.truncate(before);
            }
        }
        if self.out.len() != first {
            self.newline(self.stack.len() - 1);
        }
        self.out.push(b'}' as u16);
        Ok(())
    }
}

struct Json;
#[skathi_macros::aot_class(JSON)]
impl Json {
    #[static_method(rawJSON)]
    fn raw(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let text = string(c, args.first().copied().unwrap_or(UNDEF))?;
        let Some(NativeCell::String(source)) = c.vm.native_cell(text) else {
            return Err("JSON.rawJSON requires text.".into());
        };
        // Validate syntax in UTF-8 but retain the original UTF-16 code units, including lone surrogates.
        if !raw_scalar(&source.to_string_lossy()) {
            let message = "JSON.rawJSON requires a JSON primitive without surrounding whitespace.";
            super::errors::raise(c, crate::aot::abi::builtin::SyntaxError.id, message);
            return Err(message.into());
        }
        let object = c.new_object(NULL)?;
        let key = c.layout.intern(&c.image, "rawJSON")?;
        objects::store(c, object, key, text)?;
        super::descriptors::freeze(c, &[object])?;
        c.vm.native_cells.raw_json.insert(object);
        Ok(object)
    }

    #[static_method(isRawJSON)]
    fn is_raw(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        Ok(enc_bool(
            args.first()
                .is_some_and(|v| c.vm.native_cells.raw_json.contains(v)),
        ))
    }

    #[static_method]
    fn parse(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let value = numbers::primitive(c, args.first().copied().unwrap_or(UNDEF), "string")?;
        let text = c.primitive_units(value)?;
        parse::parse(c, &text, args.get(1).copied().unwrap_or(UNDEF))
    }

    #[static_method]
    fn stringify(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let value = args.first().copied().unwrap_or(UNDEF);
        let replacer = args.get(1).copied().unwrap_or(UNDEF);
        let space = args.get(2).copied().unwrap_or(UNDEF);
        let keys = property_list(c, replacer)?;
        let mut writer = Writer {
            replacer: c.callable(replacer).then_some(replacer),
            keys: keys.as_deref(),
            gap: indent(c, space)?,
            stack: Vec::new(),
            out: Vec::new(),
        };
        let parent = if writer.replacer.is_some() {
            holder(c, value)?
        } else {
            UNDEF
        };
        if !writer.write(c, parent, &[], value)? {
            return Ok(UNDEF);
        }
        super::strings::emit(c, writer.out)
    }
}

#[skathi_macros::aot_fn]
unsafe fn primitive(p: *const *const RuntimeTable, value: u64) -> OperationResult {
    // SAFETY: the stub roots its primitive input and expects a boxed string.
    let c = unsafe { calls(p) };
    OperationResult {
        value: Json::stringify(c, &[value]).unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::JSON_STRINGIFY_PRIMITIVE] = primitive as *const ();
}

#[cfg(test)]
mod tests {
    use crate::aot::abi::op;
    use crate::aot::{
        entry::{tests::compile, Instance},
        Image, Value,
    };

    #[test]
    fn quotes_ill_formed_utf16_without_replacement() {
        let mut out = Vec::new();
        super::quote(&mut out, [0xd800, 0, 10, 34, 92, 0xdc00].into_iter());
        assert_eq!(
            String::from_utf16(&out).unwrap(),
            r#""\ud800\u0000\n\"\\\udc00""#
        );
    }

    #[test]
    fn raw_json_requires_exactly_one_scalar() {
        for text in [
            r#""a\t\ud800""#,
            "123456789012345678901234567890",
            "-0",
            "1.200e+9999",
            "null",
            "true",
            "false",
        ] {
            assert!(super::raw_scalar(text), "{text}");
        }
        for text in [
            "", " 1", "1\n", "[]", "{}", "01", "1.", "NaN", "1e", "1,false", r#""\q""#,
        ] {
            assert!(!super::raw_scalar(text), "{text}");
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn raw_json_preserves_lexemes_and_private_brand_across_gc() {
        let bytes = compile(
            r#"
            globalThis.make = (value: string) => JSON.rawJSON(value);
            globalThis.dump = (value: unknown) => JSON.stringify([value, {n: value}]);
            globalThis.verify = (value: object) => {
                const d = Object.getOwnPropertyDescriptor(value, "rawJSON");
                return JSON.isRawJSON(value) && Object.getPrototypeOf(value) === null &&
                    Object.isFrozen(value) && d !== undefined && d.enumerable && !d.configurable && !d.writable &&
                    !JSON.isRawJSON({rawJSON: "1"}) && !JSON.isRawJSON(new Proxy(value, {})) &&
                    !JSON.isRawJSON(undefined) && !JSON.isRawJSON(null);
            };
            globalThis.surrogate = () => JSON.stringify(JSON.rawJSON('"\ud800"')).charCodeAt(1);
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this synchronous fixture uses only rooted strings, plain objects and builtins.
        unsafe {
            m.evaluate(1).unwrap();
            let make = m.global("make").unwrap();
            let dump = m.global("dump").unwrap();
            let verify = m.global("verify").unwrap();
            let surrogate = m.global("surrogate").unwrap();
            for input in [
                "123456789012345678901234567890",
                "-0",
                "1.200e+9999",
                "true",
                "null",
                r#""\u0061""#,
            ] {
                let source = m.string(input).unwrap();
                let raw = m.call(&make, &[source]).unwrap();
                let bits = raw.bits;
                m.collect(true);
                assert_eq!(
                    m.call(&verify, std::slice::from_ref(&raw))
                        .unwrap()
                        .as_bool(),
                    Some(true)
                );
                let result = m.call(&dump, &[raw]).unwrap();
                assert_eq!(
                    m.text(&result).unwrap(),
                    format!(r#"[{input},{{"n":{input}}}]"#)
                );
                m.collect(true);
                assert!(!m.vm.native_cells.raw_json.contains(&bits));
            }
            assert_eq!(
                m.call(&surrogate, &[]).unwrap().as_number(),
                Some(0xd800 as f64)
            );
            let invalid = m.string(" [1]").unwrap();
            assert!(m
                .call(&make, &[invalid])
                .unwrap_err()
                .contains("JSON.rawJSON"));
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn stringify_runs_replacer_after_to_json_and_writes_raw_results() {
        let bytes = compile(
            r#"
            globalThis.pretty = (raw: string, check: string, dump: string) => {
                const root = {list:[1, 2], skip: true, exact: {toJSON(key) {return key}}};
                return JSON[dump](root, function(key, item) {
                    if (key === "") return this[""] === root ? item : undefined;
                    if (key === "skip" || key === "1") return undefined;
                    if (key === "exact" && item === key && this === root) {
                        const n = JSON[raw]({toString() {return "9007199254740993"}});
                        return JSON[check](n) ? n : undefined;
                    }
                    return item;
                }, 2);
            };
            globalThis.select = (dump: string) => {
                const o = {order: "first", list:[{}, {order: 1, skip: false}], skip: true};
                return JSON[dump](o, ["list", "list", null, new String("order")], "\t");
            };
            globalThis.proxy = () => JSON.stringify(new Proxy(JSON.rawJSON("1"), {}));
            globalThis.wrap = () => JSON.stringify([1], null, 100);
            globalThis.big = () => JSON.stringify({id:9007199254740993n},
                (_, item) => typeof item === "bigint" ? JSON.rawJSON(item.toString()) : item);
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this fixture calls synchronous JSON builtins and closures on live values.
        unsafe {
            m.evaluate(1).unwrap();
            let args = ["rawJSON", "isRawJSON", "stringify"].map(|name| m.string(name).unwrap());
            for (name, args, expected) in [
                ("pretty", &args[..], "{\n  \"list\": [\n    1,\n    null\n  ],\n  \"exact\": 9007199254740993\n}"),
                ("select", &args[2..], "{\n\t\"list\": [\n\t\t{},\n\t\t{\n\t\t\t\"order\": 1\n\t\t}\n\t],\n\t\"order\": \"first\"\n}"),
                ("proxy", &[], r#"{"rawJSON":"1"}"#),
                ("wrap", &[], "[\n          1\n]"),
                ("big", &[], r#"{"id":9007199254740993}"#),
            ] {
                let f = m.global(name).unwrap();
                let result = m.call(&f, args).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(m.text(&result).unwrap(), expected, "{name}");
                m.collect(true);
            }
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn reviver_sees_original_literals_and_restores_exact_numbers() {
        let bytes = compile(
            r#"
            globalThis.read = (text: string) => JSON.stringify(JSON.parse(text, function(key, item, context) {
                if (key === "first") { this.next = 12; return undefined; }
                if (key === "next") return context.source === undefined ? item : 0;
                if (key === "1") return undefined;
                if (key === "list") return context.source === undefined ? item : null;
                if (key === "") return this[""] === item ? item : false;
                return context.source === undefined ? item : JSON.rawJSON(context.source);
            }));
            globalThis.zero = () => Object.is(JSON.parse("-0"), -0);
            globalThis.lone = () => JSON.parse('"\ud800"').charCodeAt(0);
            globalThis.drop = () => JSON.parse("1", () => undefined);
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this fixture uses a synchronous reviver and ordinary JSON input.
        unsafe {
            m.evaluate(1).unwrap();
            let read = m.global("read").unwrap();
            let input = m.string(r#"{"first":0, "next": 1, "list":[9007199254740993,42,1.3e+999,"\ud800","a\u0062"], "n":4, "n":-0}"#).unwrap();
            let result = m.call(&read, &[input]).unwrap();
            assert_eq!(
                m.text(&result).unwrap(),
                r#"{"next":12,"list":[9007199254740993,null,1.3e+999,"\ud800","a\u0062"],"n":-0}"#
            );
            let zero = m.global("zero").unwrap();
            assert_eq!(m.call(&zero, &[]).unwrap().as_bool(), Some(true));
            let lone = m.global("lone").unwrap();
            assert_eq!(m.call(&lone, &[]).unwrap().as_number(), Some(0xd800 as f64));
            let drop = m.global("drop").unwrap();
            assert!(m.call(&drop, &[]).unwrap().is_undefined());
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn json_roundtrip_keeps_js_property_order_and_detects_cycles() {
        let bytes = compile(
            r#"
            globalThis.parse = (text: string) => JSON.parse(text);
            globalThis.dump = (value: unknown) => JSON.stringify(value);
            globalThis.quote = (value: unknown) => typeof value === "string" ? JSON.stringify(value) : null;
            globalThis.cycle = (value: { self?: unknown }) => { value.self = value; return JSON.stringify(value); };
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        assert!(image.uses(op::JSON_STRINGIFY_PRIMITIVE));
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this synchronous module uses only native JSON methods and a plain object store.
        unsafe {
            m.evaluate(1).unwrap();
            let parse = m.global("parse").unwrap();
            let dump = m.global("dump").unwrap();
            let quote = m.global("quote").unwrap();
            let cycle = m.global("cycle").unwrap();
            let input = m
                .string(r#"{"z":true,"2":"two","1":"one","a":[null,"🎧",3.5],"__proto__":9}"#)
                .unwrap();
            let parsed = m.call(&parse, &[input]).unwrap();
            m.collect(true);
            let text = m.call(&dump, &[parsed]).unwrap();
            assert_eq!(
                m.text(&text).unwrap(),
                r#"{"1":"one","2":"two","z":true,"a":[null,"🎧",3.5],"__proto__":9}"#
            );
            let s = m.string("a\n\"b").unwrap();
            let quoted = m.call(&quote, &[s]).unwrap();
            assert_eq!(m.text(&quoted).unwrap(), r#""a\n\"b""#);
            let array = m
                .array(&[
                    Value::UNDEFINED,
                    Value::number(f64::INFINITY),
                    Value::number(-0.),
                ])
                .unwrap();
            let text = m.call(&dump, &[array]).unwrap();
            assert_eq!(m.text(&text).unwrap(), "[null,null,0]");
            assert!(m.call(&dump, &[Value::UNDEFINED]).unwrap().is_undefined());
            let object = m.object(&[]).unwrap();
            assert!(m.call(&cycle, &[object]).err().unwrap().contains("cyclic"));
        }
    }
}
