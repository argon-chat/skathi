use super::*;
use crate::aot::cell::NativeCell;
use glue::{json as kind, RjsJsonNode};

fn classify(m: &mut Vm, mut v: V) -> RjsJsonNode {
    if let Some(Cell::Aot(cell @ NativeCell::Boxed(_))) = m.cell(v) {
        v = crate::aot::entry::json_unbox(m, cell.address()).unwrap_or_else(|e| m.fail(e));
    }
    let mut node = RjsJsonNode {
        value: enc(v),
        ..Default::default()
    };
    node.kind = match v {
        U | ABS => kind::ABSENT,
        N => kind::NULL,
        T => kind::TRUE,
        F => kind::FALSE,
        _ if numeric(v) => {
            let n = f64::from_bits(v);
            if n.is_finite() {
                node.number = n;
                kind::NUMBER
            } else {
                kind::NULL
            }
        }
        _ if m.isstr(v) => {
            let units = m.string_units(v);
            node.ptr = units.as_ptr().cast();
            node.len = units.len() as u32;
            kind::STRING16
        }
        _ if m.callable(v) => kind::ABSENT,
        _ => {
            let mut target = v;
            while let Some(next) = values::proxy_target(m, target) {
                if next == U {
                    let error =
                        m.error_object("TypeError", "Cannot inspect a revoked proxy.".into());
                    m.raise(error);
                    return node;
                }
                target = next;
            }
            match m.cell(target) {
                Some(Cell::List(_) | Cell::Aot(NativeCell::Array(_))) => kind::ARRAY,
                Some(Cell::Aot(NativeCell::BigInt(_))) => kind::BIGINT,
                Some(Cell::Aot(NativeCell::Symbol(_))) => kind::ABSENT,
                _ => kind::OBJECT,
            }
        }
    };
    node
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_json_node(
    g: G,
    bits: u64,
    to_json: G,
    key: u64,
    key_atom: G,
    index: u32,
    out: *mut RjsJsonNode,
) -> i32 {
    if g.is_null() || out.is_null() {
        return glue::BAD_ARG;
    }
    // SAFETY: the caller keeps the VM, atoms and output alive for this synchronous call.
    let m = unsafe { vm(g) };
    let mut v = dec(bits);
    if m.cell(v).is_some() && !m.isstr(v) {
        let name = if to_json.is_null() {
            "toJSON"
        } else {
            unsafe { props::key(to_json) }
        };
        if let Some(method) = m.prop_read(v, name)
            && m.callable(method)
            && !m.failed()
        {
            let arg = if key != 0 {
                dec(key)
            } else if !key_atom.is_null() {
                m.string(unsafe { props::key(key_atom) }.to_owned())
            } else {
                m.string(index.to_string())
            };
            v = m.call(method, v, &[arg]);
        }
    }
    if !m.failed() {
        *out = classify(m, v);
    }
    if m.failed() {
        *out = RjsJsonNode {
            value: enc(m.take_exception()),
            ..Default::default()
        };
        return glue::EXCEPTION;
    }
    glue::OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_json_items(
    g: G,
    array: u64,
    start: u32,
    len: u32,
    to_json: G,
    out: *mut RjsJsonNode,
    cap: u32,
    count: *mut u32,
) -> i32 {
    if g.is_null() || out.is_null() || count.is_null() || cap == 0 {
        return glue::BAD_ARG;
    }
    *count = 0;
    let m = vm(g);
    if m.cell(dec(array)).is_none() || m.isstr(dec(array)) {
        return glue::BAD_ARG;
    }
    if start >= len {
        return glue::OK;
    }
    // A getter or toJSON can change the next element before the caller visits it.
    let mut value = 0;
    let status = glue::rjs_get_index(g, array, start, &mut value);
    if status != glue::OK {
        *out = RjsJsonNode {
            value,
            ..Default::default()
        };
        return status;
    }
    let status = rjs_json_node(g, value, to_json, 0, std::ptr::null_mut(), start, out);
    if status == glue::OK {
        *count = 1;
    }
    status
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_json_fields(
    g: G,
    obj: u64,
    atoms: *const G,
    n: usize,
    out: *mut u64,
    nodes: *mut RjsJsonNode,
) -> i32 {
    if g.is_null() || (n != 0 && (atoms.is_null() || out.is_null() || nodes.is_null())) {
        return glue::BAD_ARG;
    }
    let m = vm(g);
    let obj = dec(obj);
    // The embedder falls back to its ordinary property walk for dynamic descriptors.
    let Some(Cell::Obj(record)) = m.cell(obj) else {
        return glue::BAD_ARG;
    };
    if m.bridge.classes.contains(obj) || !record.getters.is_empty() || !record.setters.is_empty() {
        return glue::BAD_ARG;
    }
    for (i, &atom) in slice(atoms, n).iter().enumerate() {
        let key = props::key(atom);
        *out.add(i) = record
            .fields
            .get(key)
            .filter(|_| record.attrs.get(key).copied().unwrap_or(0) & 2 == 0)
            .map_or(0, |&value| enc(value));
    }
    for i in 0..n {
        let handle = *out.add(i);
        *nodes.add(i) = if handle != 0 && m.isstr(dec(handle)) {
            classify(m, dec(handle))
        } else {
            RjsJsonNode {
                kind: kind::UNREAD,
                ..Default::default()
            }
        };
    }
    glue::OK
}

// The flat redjs build stream uses little-endian lengths. FIELD alone borrows
// a static Rust string instead of storing its UTF-8 bytes in the stream.
struct Builder<'a> {
    code: &'a [u8],
    blobs: V,
}

impl<'a> Builder<'a> {
    fn take<const SIZE: usize>(&mut self) -> Option<[u8; SIZE]> {
        let (bytes, rest) = self.code.split_first_chunk()?;
        self.code = rest;
        Some(*bytes)
    }

    fn count(&mut self) -> Option<usize> {
        Some(u32::from_le_bytes(self.take()?) as usize)
    }

    fn text(&mut self) -> Option<&'a str> {
        let n = self.count()?;
        let (bytes, rest) = self.code.split_at_checked(n)?;
        self.code = rest;
        std::str::from_utf8(bytes).ok()
    }

    unsafe fn name(&mut self) -> Option<&'a str> {
        match self.take::<1>()?[0] {
            9 => {
                let address = usize::from_le_bytes(self.take()?);
                let len = usize::from_le_bytes(self.take()?);
                if address == 0 || len > isize::MAX as usize || address.checked_add(len).is_none() {
                    return None;
                }
                // SAFETY: only the trusted embedder emits FIELD with a process-lifetime &str.
                let bytes = unsafe { slice(address as *const u8, len) };
                std::str::from_utf8(bytes).ok()
            }
            10 => self.text(),
            _ => None,
        }
    }

    unsafe fn value(&mut self, m: &mut Vm, depth: usize) -> Option<V> {
        if depth > 128 || m.failed() {
            return None;
        }
        match self.take::<1>()?[0] {
            0 => Some(N),
            1 => Some(F),
            2 => Some(T),
            3 => Some(num(f64::from_le_bytes(self.take()?))),
            4 => Some(m.string(self.text()?.to_owned())),
            5 => match serde_json::from_str::<Json>(self.text()?) {
                Ok(value) => Some(m.import(&value)),
                Err(e) => {
                    let error = m.error_object("SyntaxError", e.to_string());
                    m.raise(error);
                    None
                }
            },
            6 => {
                let index = self.count()?;
                match m.cell(self.blobs)? {
                    Cell::List(blobs) => Some(blobs.get(index).copied().unwrap_or(U)),
                    Cell::Aot(NativeCell::Array(_)) => Some(m.get(self.blobs, &index.to_string())),
                    _ => None,
                }
            }
            7 => {
                let count = self.count()?;
                if count > self.code.len() || count > 1_000_000 {
                    return None;
                }
                let mut values = Vec::with_capacity(count);
                for _ in 0..count {
                    values.push(self.value(m, depth + 1)?);
                }
                Some(m.array(values))
            }
            8 => {
                let count = self.count()?;
                let object = m.object(None);
                for _ in 0..count {
                    let name = self.name()?;
                    let value = self.value(m, depth + 1)?;
                    if !m.define_data(object, name, value, 0) {
                        return None;
                    }
                }
                Some(object)
            }
            _ => None,
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_json_build(
    g: G,
    code: *const u8,
    len: usize,
    blobs: u64,
    out: *mut u64,
) -> i32 {
    if g.is_null() || out.is_null() || code.is_null() || len > isize::MAX as usize {
        return glue::BAD_ARG;
    }
    // SAFETY: the embedder owns this stream and its FIELD pointers for the entire call.
    let m = unsafe { vm(g) };
    let mut builder = Builder {
        code: unsafe { slice(code, len) },
        blobs: dec(blobs),
    };
    let v = unsafe { builder.value(m, 0) };
    if v.is_none() && !m.failed() {
        return glue::BAD_ARG;
    }
    unsafe { result(m, v.unwrap_or(U), out) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;

    fn machine() -> Vm {
        Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap()
    }

    fn build(m: &mut Vm, code: &[u8], blobs: V) -> (i32, V) {
        let mut out = 0;
        // SAFETY: the tests construct FIELD tags exclusively from static keys.
        let rc = unsafe {
            glue::rjs_json_build(m.red_ctx(), code.as_ptr(), code.len(), enc(blobs), &mut out)
        };
        (rc, dec(out))
    }

    fn node(m: &mut Vm, v: V) -> RjsJsonNode {
        let mut out = RjsJsonNode::default();
        // SAFETY: the value belongs to m, and the result is consumed before collection.
        let rc = unsafe {
            glue::rjs_json_node(m.red_ctx(), enc(v), null_mut(), 0, null_mut(), 0, &mut out)
        };
        assert_eq!(rc, glue::OK);
        out
    }

    fn text(code: &mut Vec<u8>, tag: u8, value: &str) {
        code.push(tag);
        code.extend_from_slice(&(value.len() as u32).to_le_bytes());
        code.extend_from_slice(value.as_bytes());
    }

    #[test]
    fn batch_reads_skip_hidden_fields_and_do_not_read_past_a_json_hook() {
        let mut m = machine();
        let g = m.red_ctx();
        let record = m.object(None);
        m.define_data(record, "x", num(42.), 0);
        m.define_data(record, "y", T, 2);
        let label = m.string("label".into());
        m.define_data(record, "s", label, 0);
        let mut nodes = [RjsJsonNode::default(); 4];
        let mut values = [1; 4];
        // SAFETY: all slots and their atoms are live for the read.
        unsafe {
            let keys = [b'x', b'y', b'z', b's'].map(|byte| glue::rjs_atom8(g, &byte, 1));
            let read = glue::rjs_json_fields(
                g,
                enc(record),
                keys.as_ptr(),
                keys.len(),
                values.as_mut_ptr(),
                nodes.as_mut_ptr(),
            );
            for atom in keys {
                glue::rjs_atom_free(g, atom);
            }
            assert_eq!(read, glue::OK);
            assert_eq!(values, [enc(num(42.)), 0, 0, enc(label)]);
            assert_eq!(nodes[3].kind, kind::STRING16);
            assert_eq!(nodes[0].kind, kind::UNREAD);
        }
        let string = m.native("String");
        m.define_data(record, "toJSON", string, 0);
        let list = m.array(vec![record, T]);
        let item = |at| {
            let mut count = 0;
            let mut nodes = [RjsJsonNode::default(); 2];
            // SAFETY: the owner keeps the array live and provides space for the whole batch.
            let status = unsafe {
                glue::rjs_json_items(
                    g,
                    enc(list),
                    at,
                    2,
                    null_mut(),
                    nodes.as_mut_ptr(),
                    2,
                    &mut count,
                )
            };
            assert_eq!(status, glue::OK);
            assert_eq!(count, 1);
            nodes[0]
        };
        let first = item(0);
        assert_eq!(m.text(dec(first.value)), "0");
        m.set(list, "1", F);
        assert_eq!(item(1).kind, kind::FALSE);
    }

    #[test]
    fn builds_nested_values_and_retains_blob_identity() {
        let mut m = machine();
        let blob = m.object(None);
        let blobs = m.array(vec![blob]);
        let mut code = vec![8, 3, 0, 0, 0, 9];
        let key = "values";
        code.extend_from_slice(&(key.as_ptr() as usize).to_le_bytes());
        code.extend_from_slice(&key.len().to_le_bytes());
        code.extend_from_slice(&[7, 5, 0, 0, 0, 0, 1, 2, 3]);
        code.extend_from_slice(&(-2.5_f64).to_le_bytes());
        text(&mut code, 4, "é\0🦀");
        text(&mut code, 10, "сырьё");
        text(&mut code, 5, r#"{"nested":[1,true]}"#);
        text(&mut code, 10, "blob");
        code.extend_from_slice(&[6, 0, 0, 0, 0]);
        let (rc, root) = build(&mut m, &code, blobs);
        assert_eq!(rc, glue::OK);
        m.scoped_roots(&[root], |m| {
            m.collect(true);
            assert_eq!(node(m, root).kind, kind::OBJECT);
            assert_eq!(m.get(root, "blob"), blob);
            let values = m.get(root, key);
            assert_eq!(node(m, values).kind, kind::ARRAY);
            let list = m.items(values).unwrap().clone();
            assert_eq!(node(m, list[0]).kind, kind::NULL);
            assert_eq!(node(m, list[1]).kind, kind::FALSE);
            assert_eq!(node(m, list[2]).kind, kind::TRUE);
            let number = node(m, list[3]);
            assert_eq!(number.kind, kind::NUMBER);
            assert_eq!(number.number, -2.5);
            let s = node(m, list[4]);
            assert_eq!(s.kind, kind::STRING16);
            // SAFETY: the rooted array keeps its string's boxed UTF-16 backing alive.
            let units = unsafe { slice(s.ptr.cast::<u16>(), s.len as usize) };
            assert!(units.iter().copied().eq("é\0🦀".encode_utf16()));
            let raw = m.get(root, "сырьё");
            assert_eq!(
                m.export(raw, 0).unwrap(),
                serde_json::json!({"nested":[1,true]})
            );
        });
    }

    #[test]
    fn node_preserves_utf16_code_units_and_json_scalar_rules() {
        let mut m = machine();
        let raw = [0x00ff, 0xd800, 0x41, 0x0000];
        let mut value = 0;
        // SAFETY: the input holds raw.len() code units for the synchronous conversion.
        assert_eq!(
            unsafe { glue::rjs_string16(m.red_ctx(), raw.as_ptr(), raw.len(), &mut value) },
            glue::OK
        );
        let s = node(&mut m, dec(value));
        assert_eq!(s.value, value);
        assert_eq!(s.kind, kind::STRING16);
        // SAFETY: no collection has occurred since the node was made.
        assert_eq!(unsafe { slice(s.ptr.cast::<u16>(), s.len as usize) }, raw);
        let bits = m.host_primitive(dec(value)).unwrap().unwrap();
        let round_trip = m.host_value(bits).unwrap();
        assert_eq!(m.text_units(round_trip), raw);
        let replacement = m.string(String::from_utf16_lossy(&raw));
        assert!(!m.equal(replacement, round_trip));
        let unit = m.sequence(round_trip, "charAt", &[num(1.)]);
        assert_eq!(m.text_units(unit), [0xd800]);
        let function = m.native("String");
        assert_eq!(node(&mut m, function).kind, kind::ABSENT);
        assert_eq!(node(&mut m, U).kind, kind::ABSENT);
        assert_eq!(node(&mut m, num(f64::INFINITY)).kind, kind::NULL);
        assert_eq!(node(&mut m, num(f64::NAN)).kind, kind::NULL);
        assert!(node(&mut m, num(-0.)).number.is_sign_negative());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn image_array_retains_blob_identity_during_json_build() {
        use crate::aot::{
            entry::{tests::compile, Instance},
            Image,
        };
        let bytes = compile("globalThis.value = {};");
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the owner stays pinned and the module roots the blob during the build.
        unsafe {
            let g = m.context();
            m.evaluate(1).unwrap();
            let value = vm(g).host_value(m.global("value").unwrap().bits).unwrap();
            let mut list = 0;
            assert_eq!(glue::rjs_array_create(g, 1, &mut list), glue::OK);
            assert_eq!(glue::rjs_define_index(g, list, 0, enc(value)), glue::OK);
            assert_eq!(Vm::fresh_array_result(g, list).unwrap(), list);
            assert_eq!(build(vm(g), &[6, 0, 0, 0, 0], dec(list)), (glue::OK, value));
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn json_node_observes_wrappers_proxies_and_bigint_after_to_json() {
        use crate::aot::{
            entry::{tests::compile, Instance},
            Image,
        };
        let bytes = compile(
            r#"
            globalThis.list = new Proxy(new Proxy([1, 2], {}), {
                get(target, key) { return key === "0" ? 9 : target[key]; }
            });
            globalThis.big = 10n;
            globalThis.box = Object(12n);
            globalThis.bool = new Boolean(false);
            globalThis.sym = Object(Symbol("tag"));
            globalThis.num = new Number(1);
            globalThis.num.valueOf = () => 42;
            globalThis.marker = {};
            globalThis.bad = new Number(2);
            globalThis.bad.valueOf = () => { throw globalThis.marker; };
            globalThis.custom = Object(3n);
            globalThis.custom.toJSON = () => new String("ok");
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the module's globals keep every handle live through the synchronous calls.
        unsafe {
            let g = m.context();
            m.evaluate(1).unwrap();
            let [list, big, boxed, boolean, symbol, number, bad, marker, custom] = [
                "list", "big", "box", "bool", "sym", "num", "bad", "marker", "custom",
            ]
            .map(|name| vm(g).host_value(m.global(name).unwrap().bits).unwrap());
            let array = node(vm(g), list);
            assert_eq!(array.kind, kind::ARRAY);
            assert_eq!(dec(array.value), list);
            assert_eq!(vm(g).prop_read(dec(array.value), "0"), Some(num(9.)));
            assert_eq!(node(vm(g), big).kind, kind::BIGINT);
            assert_eq!(node(vm(g), boxed).kind, kind::BIGINT);
            assert_eq!(node(vm(g), boolean).kind, kind::FALSE);
            assert_eq!(node(vm(g), symbol).kind, kind::OBJECT);
            let n = node(vm(g), number);
            assert_eq!(n.kind, kind::NUMBER);
            assert_eq!(n.number, 42.);
            let text = node(vm(g), custom);
            assert_eq!(text.kind, kind::STRING16);
            assert_eq!(vm(g).text(dec(text.value)), "ok");
            let mut out = RjsJsonNode::default();
            assert_eq!(
                glue::rjs_json_node(g, enc(bad), null_mut(), 0, null_mut(), 0, &mut out),
                glue::EXCEPTION
            );
            assert_eq!(dec(out.value), marker);
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn bridge_classifies_native_values_and_preserves_coercion_exceptions() {
        use crate::aot::{
            entry::{tests::compile, Instance},
            Image,
        };
        let bytes = compile(
            r#"
            globalThis.list = [1];
            globalThis.tag = Symbol("key");
            globalThis.marker = {};
            globalThis.good = { toString() { return "0x10"; } };
            globalThis.bad = { toString() { throw globalThis.marker; } };
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the owner stays pinned and the module globals retain each handle.
        unsafe {
            let g = m.context();
            m.evaluate(1).unwrap();
            let [list, tag, good, bad, marker] =
                ["list", "tag", "good", "bad", "marker"].map(|k| {
                    let value = m.global(k).unwrap();
                    vm(g).host_value(value.bits).unwrap()
                });
            assert_eq!(node(vm(g), list).kind, kind::ARRAY);
            assert_eq!(node(vm(g), tag).kind, kind::ABSENT);
            let is_array = vm(g).native("Array.isArray");
            assert_eq!(vm(g).call(is_array, U, &[list]), T);
            let mut out = 0;
            assert_eq!(glue::rjs_to_string(g, enc(good), &mut out), glue::OK);
            assert_eq!(vm(g).number(dec(out)), 16.);
            assert_eq!(glue::rjs_to_string(g, enc(bad), &mut out), glue::EXCEPTION);
            assert_eq!(dec(out), marker);
        }
    }

    #[test]
    fn to_json_receives_the_preferred_key_and_propagates_exceptions() {
        let mut m = machine();
        let object = m.object(None);
        let string = m.native("String");
        m.define_data(object, "toJSON", string, 0);
        let key = enc(m.string("explicit".into()));
        let mut out = RjsJsonNode::default();
        let g = m.red_ctx();
        // SAFETY: the test keeps the atoms and their context alive until the last call.
        unsafe {
            let method = glue::rjs_atom8(g, b"toJSON".as_ptr(), 6);
            let atom = glue::rjs_atom8(g, b"atom".as_ptr(), 4);
            for (key, name, expected) in [
                (key, atom, "explicit"),
                (0, atom, "atom"),
                (0, null_mut(), "42"),
            ] {
                assert_eq!(
                    glue::rjs_json_node(g, enc(object), method, key, name, 42, &mut out),
                    glue::OK
                );
                assert_eq!(m.text(dec(out.value)), expected);
            }
            let parse = m.native("JSON.parse");
            m.define_data(object, "toJSON", parse, 0);
            assert_eq!(
                glue::rjs_json_node(g, enc(object), method, key, atom, 42, &mut out),
                glue::EXCEPTION
            );
            assert!(m.isstr(dec(out.value)));
            assert!(!m.failed());
            glue::rjs_atom_free(g, atom);
            glue::rjs_atom_free(g, method);
        }
    }

    #[test]
    fn malformed_build_streams_and_json_syntax_errors_are_distinct() {
        let mut m = machine();
        for invalid in [
            &[][..],
            &[255],
            &[4, 1, 0, 0, 0, 255],
            &[8, 1, 0, 0, 0, 9],
            &[7, 255, 255, 255, 255],
            &[3, 0],
            &[6, 0, 0, 0, 0],
        ] {
            assert_eq!(build(&mut m, invalid, U).0, glue::BAD_ARG);
        }
        let (rc, exception) = build(&mut m, &[5, 1, 0, 0, 0, b'{'], U);
        assert_eq!(rc, glue::EXCEPTION);
        let name = m.get(exception, "name");
        assert_eq!(m.text(name), "SyntaxError");
        assert!(!m.failed());
    }
}
