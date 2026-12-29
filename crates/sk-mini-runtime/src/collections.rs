use crate::engine::{boolean, num, Vm, N, U, V};

const MAX_ITEMS: usize = 1_000_000;
const MAX_STRING: usize = 16 * 1024 * 1024;

fn at_index(raw: isize, len: usize) -> usize {
    if raw < 0 {
        len.saturating_sub(raw.unsigned_abs())
    } else {
        (raw as usize).min(len)
    }
}

fn clipped(raw: isize, len: usize) -> usize {
    (raw.max(0) as usize).min(len)
}

fn offset(raw: isize, len: usize) -> Option<usize> {
    let n = if raw < 0 {
        len.checked_sub(raw.unsigned_abs())?
    } else {
        raw as usize
    };
    (n < len).then_some(n)
}

impl Vm {
    pub(crate) fn sequence(&mut self, receiver: V, key: &str, args: &[V]) -> V {
        self.sequence_with_callbacks(receiver, key, args, false)
    }

    pub(crate) fn sequence_with_callbacks(
        &mut self,
        receiver: V,
        key: &str,
        args: &[V],
        managed: bool,
    ) -> V {
        if let Some(len) = self.items(receiver).map(Vec::len) {
            self.scoped_roots(args, |m| m.array_method(receiver, len, key, args, managed))
        } else {
            let text = self.text(receiver);
            self.string_method(text, key, args)
        }
    }

    fn array_method(&mut self, receiver: V, len: usize, key: &str, args: &[V], managed: bool) -> V {
        let arg = |i: usize| args.get(i).copied().unwrap_or(U);
        match key {
            "forEach" | "map" | "filter" | "find" | "findIndex" | "some" | "every" | "reduce"
            | "reduceRight" | "findLast" | "findLastIndex" | "flatMap" => {
                let callback = arg(0);
                if !self.callable(callback) {
                    return self.fail(format!("Array.{key} needs a callback"));
                }
                let fold = matches!(key, "reduce" | "reduceRight");
                let find = matches!(key, "find" | "findIndex" | "findLast" | "findLastIndex");
                let backwards = matches!(key, "reduceRight" | "findLast" | "findLastIndex");
                let mut acc = args.get(1).copied();
                let mut out = Vec::new();
                // Snapshot length, but fetch each element after any mutation by earlier callbacks.
                for iteration in 0..len {
                    let i = if backwards {
                        len - iteration - 1
                    } else {
                        iteration
                    };
                    let value = match self.items(receiver).and_then(|a| a.get(i)).copied() {
                        Some(value) => value,
                        None if find => U,
                        None if key == "map" => {
                            return self.fail("Sparse map results are unsupported");
                        }
                        None => continue,
                    };
                    let pos = num(i as f64);
                    if fold {
                        acc = Some(if let Some(prev) = acc {
                            self.array_callback(callback, U, &[prev, value, pos, receiver], managed)
                        } else {
                            value
                        });
                        if self.failed() {
                            return U;
                        }
                        continue;
                    }
                    let result =
                        self.array_callback(callback, arg(1), &[value, pos, receiver], managed);
                    if self.failed() {
                        return U;
                    }
                    let start = out.len();
                    match key {
                        "forEach" => (),
                        "map" => out.push(result),
                        "flatMap" => {
                            if let Some(part) = self.items(result) {
                                if out.len() + part.len() > MAX_ITEMS {
                                    return self.fail("Array.flatMap result is too large");
                                }
                                out.extend_from_slice(part);
                            } else {
                                out.push(result)
                            }
                        }
                        "filter" if self.truth(result) => out.push(value),
                        "find" | "findLast" if self.truth(result) => return value,
                        "findIndex" | "findLastIndex" if self.truth(result) => return pos,
                        "some" if self.truth(result) => return boolean(true),
                        "every" if !self.truth(result) => return boolean(false),
                        _ => (),
                    }
                    self.keep_results(&out[start..]);
                }
                match key {
                    "map" | "filter" | "flatMap" => self.array(out),
                    "reduce" | "reduceRight" => acc.unwrap_or_else(|| {
                        self.fail("Reduce of empty array with no initial value")
                    }),
                    "findIndex" | "findLastIndex" => num(-1.),
                    "some" | "every" => boolean(key == "every"),
                    _ => U,
                }
            }
            "push" | "unshift" => {
                if len + args.len() > MAX_ITEMS {
                    return self.fail("Array exceeds the item limit");
                }
                self.mutate_items(receiver, |target| {
                    if key == "push" {
                        target.extend_from_slice(args)
                    } else {
                        target.splice(..0, args.iter().copied());
                    }
                    num(target.len() as f64)
                })
                .unwrap()
            }
            "pop" | "shift" => self
                .mutate_items(receiver, |target| {
                    if key == "pop" {
                        target.pop().unwrap_or(U)
                    } else if target.is_empty() {
                        U
                    } else {
                        target.remove(0)
                    }
                })
                .unwrap(),
            "slice" | "fill" => {
                let idx = usize::from(key == "fill");
                let start = at_index(self.number(arg(idx)) as isize, len);
                let end = if arg(idx + 1) == U {
                    len
                } else {
                    at_index(self.number(arg(idx + 1)) as isize, len)
                }
                .max(start);
                if key == "fill" {
                    self.items_mut(receiver).unwrap()[start..end].fill(arg(0));
                    receiver
                } else {
                    let values = self.items(receiver).unwrap()[start..end].to_vec();
                    self.array(values)
                }
            }
            "splice" => {
                let start = at_index(self.number(arg(0)) as isize, len);
                let remove = match args.len() {
                    0 => 0,
                    1 => len - start,
                    _ => (self.number(arg(1)) as usize).min(len - start),
                };
                let insert = args.get(2..).unwrap_or_default();
                if len - remove + insert.len() > MAX_ITEMS {
                    return self.fail("Array.splice result is too large");
                }
                let values = self
                    .mutate_items(receiver, |target| {
                        target
                            .splice(start..start + remove, insert.iter().copied())
                            .collect()
                    })
                    .unwrap();
                self.array(values)
            }
            "reverse" => {
                self.items_mut(receiver).unwrap().reverse();
                receiver
            }
            "toReversed" => {
                let values = self
                    .items(receiver)
                    .unwrap()
                    .iter()
                    .rev()
                    .copied()
                    .collect();
                self.array(values)
            }
            "concat" => {
                let mut values = self.items(receiver).unwrap().clone();
                for &v in args {
                    if let Some(group) = self.items(v) {
                        if values.len() + group.len() > MAX_ITEMS {
                            return self.fail("Array.concat result is too large");
                        }
                        values.extend_from_slice(group);
                    } else {
                        values.push(v)
                    }
                }
                self.array(values)
            }
            "join" | "toString" => {
                let sep = if key == "toString" || arg(0) == U {
                    ",".to_owned()
                } else {
                    self.text(arg(0))
                };
                let mut out = String::new();
                for i in 0..len {
                    if i > 0 {
                        out.push_str(&sep)
                    }
                    let v = self.items(receiver).unwrap()[i];
                    if v != U && v != N && v != receiver {
                        out.push_str(&self.text(v))
                    }
                    if out.len() > MAX_STRING {
                        return self.fail("Array.join result is too large");
                    }
                }
                self.string(out)
            }
            "indexOf" | "includes" | "lastIndexOf" => {
                let sought = arg(0);
                let backwards = key == "lastIndexOf";
                let from = if backwards && args.len() < 2 {
                    len as isize - 1
                } else {
                    self.number(arg(1)) as isize
                };
                let start = if backwards { 0 } else { at_index(from, len) };
                let end = if backwards {
                    (if from < 0 {
                        (len as isize + from + 1).max(0) as usize
                    } else {
                        from as usize + 1
                    })
                    .min(len)
                } else {
                    len
                };
                let mut found = -1.;
                for j in start..end {
                    let i = if backwards { end - j - 1 } else { j };
                    let v = self.items(receiver).unwrap()[i];
                    if self.equal(v, sought)
                        || key == "includes" && !self.equal(v, v) && !self.equal(sought, sought)
                    {
                        found = i as f64;
                        break;
                    }
                }
                if key == "includes" {
                    boolean(found >= 0.)
                } else {
                    num(found)
                }
            }
            "at" => offset(self.number(arg(0)) as isize, len)
                .map(|i| self.items(receiver).unwrap()[i])
                .unwrap_or(U),
            "entries" | "keys" | "values" => {
                let mut out = Vec::with_capacity(len);
                for i in 0..len {
                    let v = self.items(receiver).unwrap()[i];
                    let idx = num(i as f64);
                    out.push(match key {
                        "entries" => self.array(vec![idx, v]),
                        "keys" => idx,
                        _ => v,
                    });
                }
                self.array(out)
            }
            _ => self.fail(format!("Unsupported array method {key}")),
        }
    }

    fn utf16_string(&mut self, s: &[u16]) -> V {
        match String::from_utf16(s) {
            Ok(text) => self.string(text),
            Err(_) => self.fail("Isolated UTF-16 surrogate is unsupported"),
        }
    }

    fn string_method(&mut self, text: String, key: &str, args: &[V]) -> V {
        let arg = |i: usize| args.get(i).copied().unwrap_or(U);
        let trim = |c: char| c == '\u{feff}' || c.is_whitespace() && c != '\u{0085}';
        match key {
            "trim" => self.string(text.trim_matches(trim).into()),
            "trimEnd" => self.string(text.trim_end_matches(trim).into()),
            "trimStart" => self.string(text.trim_start_matches(trim).into()),
            "toString" | "valueOf" => self.string(text),
            "toUpperCase" => self.string(text.to_uppercase()),
            "toLowerCase" => self.string(text.to_lowercase()),
            "split" => {
                let limit = if arg(1) == U {
                    u32::MAX as usize
                } else {
                    self.number(arg(1)).trunc().rem_euclid(4294967296.) as usize
                };
                let mut out = Vec::new();
                if limit == 0 {
                    return self.array(out);
                }
                if arg(0) == U {
                    out.push(self.string(text));
                    return self.array(out);
                }
                let sep = self.text(arg(0));
                if sep.is_empty() {
                    for unit in text.encode_utf16().take(limit) {
                        if out.len() >= MAX_ITEMS {
                            return self.fail("String.split result is too large");
                        }
                        out.push(self.utf16_string(&[unit]));
                        if self.failed() {
                            return U;
                        }
                    }
                } else {
                    for piece in text.split(&sep).take(limit) {
                        if out.len() >= MAX_ITEMS {
                            return self.fail("String.split result is too large");
                        }
                        out.push(self.string(piece.into()));
                    }
                }
                self.array(out)
            }
            "repeat" => {
                let n = self.number(arg(0)).trunc();
                if n < 0.
                    || !n.is_nan() && !n.is_finite()
                    || (n as usize).saturating_mul(text.len()) > MAX_STRING
                {
                    return self.fail("Invalid String.repeat length");
                }
                self.string(if text.is_empty() {
                    text
                } else {
                    text.repeat(n as usize)
                })
            }
            "padStart" | "padEnd" => {
                let length = self.number(arg(0)) as usize;
                let count = length.saturating_sub(text.encode_utf16().count());
                if count == 0 {
                    return self.string(text);
                }
                let pattern = if arg(1) == U {
                    " ".to_owned()
                } else {
                    self.text(arg(1))
                };
                if pattern.is_empty() {
                    return self.string(text);
                }
                if count > MAX_STRING {
                    return self.fail("Invalid padding length");
                }
                let units: Vec<_> = pattern.encode_utf16().cycle().take(count).collect();
                let Ok(pad) = String::from_utf16(&units) else {
                    return self.fail("Cannot split a UTF-16 pair in padding");
                };
                self.string(if key == "padStart" {
                    pad + &text
                } else {
                    text + &pad
                })
            }
            "startsWith" | "endsWith" | "includes" | "indexOf" | "lastIndexOf" => {
                let source = text.encode_utf16().collect::<Vec<_>>();
                let query = self.text(arg(0)).encode_utf16().collect::<Vec<_>>();
                let len = source.len();
                let pos = self.number(arg(1));
                let at = if key == "endsWith" && arg(1) == U || key == "lastIndexOf" && pos.is_nan()
                {
                    len
                } else {
                    clipped(pos as isize, len)
                };
                if key == "startsWith" {
                    return boolean(source[at..].starts_with(&query));
                }
                if key == "endsWith" {
                    return boolean(source[..at].ends_with(&query));
                }
                let found = if query.is_empty() {
                    Some(at)
                } else if key == "lastIndexOf" {
                    source[..(at + query.len()).min(len)]
                        .windows(query.len())
                        .rposition(|w| w == query)
                } else {
                    source[at..]
                        .windows(query.len())
                        .position(|w| w == query)
                        .map(|i| i + at)
                };
                if key == "includes" {
                    boolean(found.is_some())
                } else {
                    num(found.map_or(-1., |i| i as f64))
                }
            }
            "charAt" | "charCodeAt" | "at" | "slice" | "substring" => {
                let source = text.encode_utf16().collect::<Vec<_>>();
                let len = source.len();
                let start = self.number(arg(0)) as isize;
                if key == "slice" || key == "substring" {
                    let normalize = if key == "slice" { at_index } else { clipped };
                    let a = normalize(start, len);
                    let b = if arg(1) == U {
                        len
                    } else {
                        normalize(self.number(arg(1)) as isize, len)
                    };
                    let begin = if key == "substring" { a.min(b) } else { a };
                    return self.utf16_string(&source[begin..a.max(b)]);
                }
                let index = if key == "at" {
                    offset(start, len)
                } else {
                    (start >= 0 && (start as usize) < len).then_some(start as usize)
                };
                match (key, index) {
                    ("charCodeAt", Some(i)) => num(source[i] as f64),
                    ("charCodeAt", None) => num(f64::NAN),
                    (_, Some(i)) => self.utf16_string(&source[i..i + 1]),
                    ("at", None) => U,
                    _ => self.string(String::new()),
                }
            }
            _ => self.fail(format!("Unsupported string method {key}")),
        }
    }
}
