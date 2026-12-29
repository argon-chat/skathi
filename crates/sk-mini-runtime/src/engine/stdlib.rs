use super::*;
impl Vm {
    pub(crate) fn sequence_iterator(&mut self, source: V, key: &str) -> V {
        let mode = match key {
            "keys" => IterMode::Keys,
            "entries" => IterMode::Entries,
            _ => IterMode::Values,
        };
        self.alloc(Cell::Iter(source, 0, mode))
    }

    pub(super) fn iterator_next(&mut self, iterator: V) -> Option<Option<V>> {
        let &Cell::Iter(source, index, mode) = self.cell(iterator)? else {
            return None;
        };
        let item = self.sequence_item(source, index);
        let Some(Cell::Iter(source, cursor, _)) = self.cell_mut(iterator) else {
            unreachable!()
        };
        let Some(value) = item else {
            *source = U;
            return Some(None);
        };
        *cursor += 1;
        let key = num(index as f64);
        Some(Some(match mode {
            IterMode::Keys => key,
            IterMode::Values => value,
            IterMode::Entries => self.array(vec![key, value]),
        }))
    }

    pub(super) fn literal(&self, i: V) -> String {
        self.text(self.literals[i as usize])
    }
    pub(super) fn native(&mut self, key: &str) -> V {
        if let Some(&v) = self.builtins.get(key) {
            return v;
        }
        let v = self.alloc(Cell::Native(key.to_string()));
        if self.builtins.len() < 4096 {
            self.builtins.insert(key.to_owned(), v);
        }
        v
    }
    pub(super) fn get(&mut self, v: V, key: &str) -> V {
        if self.failed() {
            return U;
        }
        if matches!(v, U | N | ABS) {
            return self.fail(format!("Cannot read {key} of {}", self.text(v)));
        }
        if let Some(val) = self.prop_read(v, key) {
            return val;
        }
        if let Some(x) = self.buffer_get(v, key) {
            return x;
        }
        if (key == "bind" && self.callable(v)
            || matches!(key, "transfer" | "transferToFixedLength" | "resize") && self.is_buffer(v))
            && (!self.native_cells.active.is_null() || !self.native_cells.owner.is_null())
        {
            return crate::aot::entry::wrapper_method(self, v, key)
                .unwrap_or_else(|e| self.fail(e));
        }
        if matches!(self.cell(v), Some(Cell::Iter(..))) {
            match key {
                "next" => return self.native("Iterator.prototype.next"),
                "\0s0" => return self.native("Iterator.prototype.iterator"),
                _ => {}
            }
        }
        if key == "\0s0" && self.sequence_len(v).is_some() {
            return self.native("Array.prototype.values");
        }
        if key.starts_with('\0') {
            return U;
        }
        if matches!(self.cell(v), Some(Cell::Promise(_))) {
            return match key {
                "then" | "catch" | "finally" => self.native(&format!("Promise.prototype.{key}")),
                "constructor" => self.native("Promise"),
                _ => U,
            };
        }
        if let Some(Cell::Map(entries)) = self.cell(v) {
            return if key == "size" {
                num(entries.len() as f64)
            } else {
                self.native(&format!("map.{key}"))
            };
        }
        if v == self.global && key == "globalThis" {
            return v;
        }
        let len = self.sequence_len(v);
        if len.is_some() || self.isstr(v) {
            if key == "length" {
                return num(len.unwrap_or_else(|| self.text(v).encode_utf16().count()) as f64);
            }
            if let Some(i) = self.sequence_index(v, key) {
                if len.is_some() {
                    return self.sequence_item(v, i).unwrap_or(U);
                }
                return self.sequence(v, "at", &[num(i as f64)]);
            }
            let known = if self.isstr(v) {
                matches!(
                    key,
                    "trim"
                        | "trimEnd"
                        | "trimStart"
                        | "toString"
                        | "valueOf"
                        | "toUpperCase"
                        | "toLowerCase"
                        | "split"
                        | "repeat"
                        | "padStart"
                        | "padEnd"
                        | "startsWith"
                        | "endsWith"
                        | "includes"
                        | "indexOf"
                        | "lastIndexOf"
                        | "charAt"
                        | "charCodeAt"
                        | "at"
                        | "slice"
                        | "substring"
                )
            } else {
                matches!(
                    key,
                    "map"
                        | "forEach"
                        | "filter"
                        | "find"
                        | "findIndex"
                        | "some"
                        | "every"
                        | "reduce"
                        | "reduceRight"
                        | "findLast"
                        | "findLastIndex"
                        | "flatMap"
                        | "push"
                        | "unshift"
                        | "pop"
                        | "shift"
                        | "slice"
                        | "fill"
                        | "splice"
                        | "reverse"
                        | "toReversed"
                        | "concat"
                        | "join"
                        | "toString"
                        | "indexOf"
                        | "includes"
                        | "lastIndexOf"
                        | "at"
                        | "entries"
                        | "keys"
                        | "values"
                        | "subarray"
                        | "set"
                )
            };
            return if known {
                self.native(&format!("seq.{key}"))
            } else {
                U
            };
        }
        if numeric(v) {
            return self.native(&format!("number.{key}"));
        }
        if let Some(Cell::Native(name)) = self.cell(v) {
            let path = format!("{name}.{key}");
            return match path.as_str() {
                "Symbol.iterator" => self.string("\0s0".into()),
                "Symbol.toStringTag" => self.string("\0s1".into()),
                "Symbol.asyncIterator" => self.string("\0s2".into()),
                "Symbol.hasInstance" => self.string("\0s3".into()),
                "Symbol.toPrimitive" => self.string(SYMBOL_TO_PRIMITIVE.into()),
                "Math.PI" => num(std::f64::consts::PI),
                "Math.E" => num(std::f64::consts::E),
                _ => self.native(&path),
            };
        }
        if v == self.global {
            return match key {
                "localStorage" | "WeakRef" | "Symbol" | "Reflect" | "RegExp" | "Date" | "Set"
                | "TypeError" | "SyntaxError" | "RangeError" | "ReferenceError" | "EvalError"
                | "URIError" | "AggregateError" | "ArrayBuffer" | "Uint8ClampedArray"
                | "Uint32Array" | "Int8Array" | "Int16Array" | "BigInt64Array"
                | "BigUint64Array" | "DataView" | "TOML" | "Frequency" | "Map" | "Float32Array"
                | "Uint8Array" | "Float64Array" | "Int32Array" | "Uint16Array" | "Promise"
                | "queueMicrotask" | "Error" | "JSON" | "Math" | "Array" | "Object" | "Number"
                | "String" | "Boolean" | "console" => self.native(key),
                "undefined" | "PressureObserver" => U,
                "NaN" => num(f64::NAN),
                "Infinity" => num(f64::INFINITY),
                _ => crate::aot::entry::read_global(self, key).unwrap_or_else(|e| self.fail(e)),
            };
        }
        U
    }
    pub(super) fn set(&mut self, v: V, key: &str, val: V) -> V {
        if self.failed() {
            return U;
        }
        let typed = matches!(self.cell(v), Some(Cell::Typed));
        if typed {
            if let Some(i) = crate::aot::entry::typed_index_name(key) {
                self.typed_set(v, i, val);
                return val;
            }
            if matches!(
                key,
                "length" | "byteLength" | "byteOffset" | "buffer" | "BYTES_PER_ELEMENT"
            ) {
                return val;
            }
        }
        if self.props(v).is_some_and(|o| o.frozen) {
            return self.fail("Object is frozen");
        }
        if self.prop_write(v, key, val) {
            return val;
        }
        let object = if typed {
            self.props_mut(v)
        } else {
            self.cell_mut(v).and_then(Cell::object_mut)
        };
        if let Some(o) = object {
            o.fields.insert(key.into(), val);
            return val;
        }
        if self.items(v).is_some() {
            if key == "length" {
                let n = self.number(val);
                if !(0.0..=1000000.0).contains(&n) || n.fract() != 0. {
                    return self.fail("Invalid array length");
                }
                self.mutate_items(v, |xs| xs.resize(n as usize, U)).unwrap();
                return val;
            }
            if let Ok(i) = key.parse::<usize>()
                && i < 1000000
            {
                self.mutate_items(v, |xs| {
                    if i >= xs.len() {
                        xs.resize(i + 1, U)
                    }
                    xs[i] = val;
                })
                .unwrap();
                return val;
            }
        }
        self.fail(format!("Invalid write to {key}"))
    }
    fn math(&mut self, key: &str, args: &[V]) -> V {
        let x = self.number(args.first().copied().unwrap_or(U));
        let y = self.number(args.get(1).copied().unwrap_or(U));
        num(match key {
            "min" | "max" => {
                let min = key == "min";
                let mut best = if min {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                };
                for &v in args {
                    let n = self.number(v);
                    if n.is_nan() {
                        return num(n);
                    }
                    best = if min { best.min(n) } else { best.max(n) }
                }
                best
            }
            "round" => {
                if x < 0. && x >= -0.5 {
                    -0.
                } else {
                    (x + 0.5).floor()
                }
            }
            "floor" => x.floor(),
            "ceil" => x.ceil(),
            "abs" => x.abs(),
            "trunc" => x.trunc(),
            "sign" => {
                if x == 0. {
                    x
                } else {
                    x.signum()
                }
            }
            "sin" => x.sin(),
            "cos" => x.cos(),
            "tanh" => x.tanh(),
            "sqrt" => x.sqrt(),
            "pow" => x.powf(y),
            "exp" => x.exp(),
            "log" => x.ln(),
            "log10" => x.log10(),
            "random" => {
                let mut s = self.rng;
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                self.rng = s;
                s as f64 / 4294967296.
            }
            _ => return self.fail(format!("Unsupported Math.{key}")),
        })
    }
    pub(super) fn builtin(&mut self, key: &str, receiver: V, args: &[V], managed: bool) -> V {
        let a = args.first().copied().unwrap_or(U);
        let b = args.get(1).copied().unwrap_or(U);
        if key == "Promise" || key.starts_with("Promise.") || key == "queueMicrotask" {
            return self.promise_call(key, receiver, args, managed);
        }
        if let Some(x) = self.buffer_builtin(key, receiver, args) {
            return x;
        }
        if let Some(x) = self.intrinsic(key, receiver, args) {
            return x;
        }
        if let Some(k) = key.strip_prefix("seq.") {
            if matches!(self.cell(receiver), Some(Cell::Typed))
                && matches!(k, "push" | "pop" | "splice" | "shift" | "unshift")
            {
                return self.fail("Cannot resize typed array");
            }
            return self.sequence_with_callbacks(receiver, k, args, managed);
        }
        if let Some(k) = key.strip_prefix("Math.") {
            return self.math(k, args);
        }
        if let Some(k) = key.strip_prefix("map.") {
            return self.map_method(k, receiver, args, managed);
        }
        match key {
            "Symbol.for" => {
                crate::aot::entry::registered_symbol(self, a).unwrap_or_else(|e| self.fail(e))
            }
            "Map" => {
                if a == U {
                    self.alloc(Cell::Map(vec![]))
                } else {
                    self.fail("Use new Map() without arguments")
                }
            }
            "TOML.stringify" => match self
                .export(a, 0)
                .and_then(|v| toml::to_string(&v).map_err(|e| e.to_string()))
            {
                Ok(s) => self.string(s),
                Err(e) => self.fail(e),
            },
            "TOML.parse" => match toml::from_str::<Json>(&self.text(a)) {
                Ok(v) => self.import(&v),
                Err(e) => self.fail(e.to_string()),
            },
            "Frequency.hz" => {
                let obj = self.object(None);
                let period = self.object(None);
                self.set(period, "totalSeconds", num(1. / self.number(a)));
                self.set(obj, "period", period);
                obj
            }
            "Object.fromEntries" => {
                let obj = self.object(None);
                let Some(xs) = self.sequence_snapshot(a) else {
                    return self.fail("Expected pairs");
                };
                for entry in xs {
                    let k = self.get(entry, "0");
                    let v = self.get(entry, "1");
                    self.set(obj, &self.text(k), v);
                }
                obj
            }
            "%CompilerHelpers%.arrayFromLength" | "Array.from" => {
                let indexed = key == "Array.from";
                let n = if indexed { self.get(a, "length") } else { a };
                let len = self.number(n);
                if !(0.0..=1_000_000.0).contains(&len) {
                    return self.fail("Invalid Array.from length");
                }
                let this = args.get(2).copied().unwrap_or(U);
                self.scoped_roots(args, |m| {
                    let mut out = Vec::with_capacity(len as usize);
                    for i in 0..len as usize {
                        let x = if indexed { m.get(a, &i.to_string()) } else { U };
                        let item = if b == U {
                            x
                        } else {
                            m.array_callback(b, this, &[x, num(i as f64)], managed)
                        };
                        if m.failed() {
                            return U;
                        }
                        m.keep_results(&[item]);
                        out.push(item);
                    }
                    m.array(out)
                })
            }

            "console.log" => {
                eprintln!(
                    "{}",
                    args.iter()
                        .map(|&x| self.text(x))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
                U
            }
            "JSON.parse" => match serde_json::from_str::<Json>(&self.text(a)) {
                Ok(v)
                    if !self.native_cells.owner.is_null()
                        || !self.native_cells.active.is_null() =>
                {
                    crate::aot::entry::import_json(self, v).unwrap_or_else(|e| self.fail(e))
                }
                Ok(v) => self.import(&v),
                Err(e) => self.fail(e.to_string()),
            },
            "JSON.stringify" => match self.export(a, 0) {
                Ok(v) => self.string(v.to_string()),
                Err(e) => self.fail(e),
            },
            "navigator.clipboard.writeText" => {
                self.clipboard = Some(self.text(a));
                self.promise_resolve(U)
            }
            "Error" | "TypeError" | "RangeError" | "SyntaxError" | "ReferenceError" => {
                self.error_object(key, self.text(a))
            }
            "localStorage.getItem" => {
                if let Some(value) = self.storage.get(&self.text(a)) {
                    self.string(value.clone())
                } else {
                    N
                }
            }
            "localStorage.setItem" => {
                self.storage.insert(self.text(a), self.text(b));
                self.dirty = true;
                U
            }
            "localStorage.removeItem" => {
                self.storage.remove(&self.text(a));
                self.dirty = true;
                U
            }
            "localStorage.clear" => {
                self.storage.clear();
                self.dirty = true;
                U
            }
            "Number" => num(if args.is_empty() { 0. } else { self.number(a) }),
            "Boolean" => boolean(self.truth(a)),
            "String" => {
                if args.is_empty() {
                    self.string(String::new())
                } else {
                    self.string_value(a)
                }
            }
            "number.toFixed" => {
                let d = (self.number(a) as usize).min(100);
                self.string(format!("{:.*}", d, self.number(receiver)))
            }
            "number.toString" => {
                let n = self.number(receiver);
                let s = match self.number(a) as u32 {
                    16 => format!("{:x}", n as i64),
                    2 => format!("{:b}", n as i64),
                    _ => self.text(receiver),
                };
                self.string(s)
            }
            "Number.isFinite" => boolean(numeric(a) && self.number(a).is_finite()),
            "Array.isArray" => boolean(matches!(
                self.cell(a),
                Some(Cell::List(_) | Cell::Aot(crate::aot::cell::NativeCell::Array(_)))
            )),
            "Object.assign" => {
                for &src in args.iter().skip(1) {
                    if let Some(o) = self.cell(src).and_then(Cell::object) {
                        for (k, v) in o.fields.clone() {
                            if k.starts_with('\0')
                                || self
                                    .props(src)
                                    .and_then(|o| o.attrs.get(&k))
                                    .copied()
                                    .unwrap_or(0)
                                    & 2
                                    != 0
                            {
                                continue;
                            }
                            self.set(a, &k, v);
                        }
                    }
                }
                a
            }
            "Object.keys" => {
                let keys = self
                    .enumerable(a, false)
                    .into_iter()
                    .map(|k| self.string(k))
                    .collect();
                self.array(keys)
            }
            _ => self.fail(format!("Unsupported native function {key}")),
        }
    }
}
impl Vm {
    fn intrinsic(&mut self, key: &str, this: V, args: &[V]) -> Option<V> {
        let a = args.first().copied().unwrap_or(U);
        let b = args.get(1).copied().unwrap_or(U);
        Some(match key {
            "Error.prototype.toString" => {
                let n = self.get(this, "name");
                let msg = self.get(this, "message");
                let name = self.text(n);
                let message = self.text(msg);
                self.string(if message.is_empty() {
                    name
                } else {
                    format!("{name}: {message}")
                })
            }
            "WeakRef" => {
                let v = self.object(None);
                self.gc.kept.insert(a);
                self.bridge.weak_refs.insert(v, a);
                let f = self.native("WeakRef.prototype.deref");
                self.define_data(v, "deref", f, 2);
                v
            }
            "WeakRef.prototype.deref" => {
                let target = self.bridge.weak_refs.get(&this).copied().unwrap_or(U);
                if target != U {
                    self.gc.kept.insert(target);
                }
                target
            }
            "Set" => self.alloc(Cell::Map(vec![])),
            "Map.prototype.entries" | "Set.prototype.values" => {
                let list = self.map_call(
                    if key.starts_with("Map") {
                        "entries"
                    } else {
                        "keys"
                    },
                    this,
                    &[],
                );
                self.sequence_iterator(list, "values")
            }
            "Map.prototype.set" => self.map_call("set", this, args),
            "Set.prototype.add" => self.map_call("set", this, &[a, a]),
            "Array.prototype.values" => self.sequence_iterator(this, "values"),
            "Iterator.prototype.iterator" => this,
            "Iterator.prototype.next" => {
                let Some(next) = self.iterator_next(this) else {
                    return Some(self.fail("Invalid iterator"));
                };
                let o = self.object(None);
                self.set(o, "done", boolean(next.is_none()));
                self.set(o, "value", next.unwrap_or(U));
                o
            }
            "Object" => {
                if idx(a).is_some() {
                    a
                } else {
                    self.object(None)
                }
            }
            "Object.create" => self.object(idx(a).map(|_| a)),
            "Object.getPrototypeOf" => self.props(a).and_then(|o| o.proto).unwrap_or(N),
            "Object.freeze" => {
                if let Some(o) = self.props_mut(a) {
                    for k in o.fields.keys() {
                        *o.attrs.entry(k.clone()).or_default() |= 5;
                    }
                    o.frozen = true;
                }
                a
            }
            "Object.isFrozen" => boolean(self.props(a).is_some_and(|o| o.frozen)),
            "Object.prototype.toString" => {
                let tag = self
                    .prop_read(this, "\0s1")
                    .map(|v| self.text(v))
                    .or_else(|| self.bridge.classes.name(this).map(str::to_owned))
                    .unwrap_or_else(|| "Object".into());
                self.string(format!("[object {tag}]"))
            }
            "Reflect.construct" => {
                crate::aot::entry::reflect_construct(self, args).unwrap_or_else(|e| self.fail(e))
            }
            "Reflect.set" => {
                self.set(a, &self.text(b), args.get(2).copied().unwrap_or(U));
                boolean(!self.failed())
            }
            "Reflect.get" => self.get(a, &self.text(b)),
            "TypedArray.prototype.buffer.get" => self
                .buffer_get(this, "buffer")
                .unwrap_or_else(|| self.fail("Invalid TypedArray")),
            "Object.getOwnPropertyDescriptor" => {
                let k = self.text(b);
                let Some(obj) = self.props(a) else {
                    return Some(U);
                };
                let val = obj.fields.get(&k).copied();
                let get = obj.getters.get(&k).copied();
                let set = obj.setters.get(&k).copied();
                let attr = obj.attrs.get(&k).copied().unwrap_or_default();
                if val.is_none() && get.is_none() && set.is_none() {
                    return Some(U);
                }
                let d = self.object(None);
                if let Some(v) = val {
                    self.set(d, "value", v);
                    self.set(d, "writable", boolean(attr & 1 == 0));
                } else {
                    self.set(d, "get", get.unwrap_or(U));
                    self.set(d, "set", set.unwrap_or(U));
                }
                self.set(d, "enumerable", boolean(attr & 2 == 0));
                self.set(d, "configurable", boolean(attr & 4 == 0));
                d
            }
            _ => return None,
        })
    }
}
