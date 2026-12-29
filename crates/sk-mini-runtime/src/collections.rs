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

pub(crate) fn change_case(source: impl ExactSizeIterator<Item = u16>, upper: bool) -> Vec<u16> {
    let mut result = Vec::with_capacity(source.len());
    let mut run = String::new();
    let convert = |run: &str| {
        if upper {
            run.to_uppercase()
        } else {
            run.to_lowercase()
        }
    };
    // Lowercasing needs the context of a whole run for Greek final sigma.
    for ch in char::decode_utf16(source) {
        match ch {
            Ok(ch) => run.push(ch),
            Err(e) => {
                result.extend(convert(&run).encode_utf16());
                run.clear();
                result.push(e.unpaired_surrogate());
            }
        }
    }
    result.extend(convert(&run).encode_utf16());
    result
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
        if let Some(len) = self.sequence_len(receiver) {
            self.scoped_roots(args, |m| m.array_method(receiver, len, key, args, managed))
        } else {
            self.string_method(receiver, key, args)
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
                    let value = match self.sequence_item(receiver, i) {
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
                            if let Some(count) = self.sequence_len(result) {
                                if out.len() + count > MAX_ITEMS {
                                    return self.fail("Array.flatMap result is too large");
                                }
                                out.extend(
                                    (0..count).map(|i| self.sequence_item(result, i).unwrap()),
                                );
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
                let mut values = self.sequence_snapshot(receiver).unwrap();
                values.reverse();
                self.array(values)
            }
            "concat" => {
                let mut values = self.sequence_snapshot(receiver).unwrap();
                for &v in args {
                    if let Some(count) = self.sequence_len(v) {
                        if values.len() + count > MAX_ITEMS {
                            return self.fail("Array.concat result is too large");
                        }
                        values.extend((0..count).map(|i| self.sequence_item(v, i).unwrap()));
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
                    let v = self.sequence_item(receiver, i).unwrap();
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
                    let v = self.sequence_item(receiver, i).unwrap();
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
                .and_then(|i| self.sequence_item(receiver, i))
                .unwrap_or(U),
            "entries" | "keys" | "values" => self.sequence_iterator(receiver, key),
            _ => self.fail(format!("Unsupported array method {key}")),
        }
    }

    fn string_method(&mut self, receiver: V, key: &str, args: &[V]) -> V {
        let arg = |i: usize| args.get(i).copied().unwrap_or(U);
        match key {
            "trim" | "trimEnd" | "trimStart" => {
                let source = self.text_units(receiver);
                let mut part = source.as_slice();
                let space = |&unit: &u16| {
                    char::from_u32(u32::from(unit))
                        .is_some_and(|c| c == '\u{feff}' || c.is_whitespace() && c != '\u{85}')
                };
                while key != "trimEnd" && part.first().is_some_and(space) {
                    part = &part[1..];
                }
                while key != "trimStart" && part.last().is_some_and(space) {
                    part = &part[..part.len() - 1];
                }
                self.utf16_string(part)
            }
            "toString" | "valueOf" => receiver,
            "toUpperCase" | "toLowerCase" => {
                let units =
                    change_case(self.text_units(receiver).into_iter(), key == "toUpperCase");
                self.utf16_string(&units)
            }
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
                    out.push(receiver);
                    return self.array(out);
                }
                let source = self.text_units(receiver);
                let sep = self.text_units(arg(0));
                let mut rest = source.as_slice();
                while out.len() < limit {
                    if sep.is_empty() && rest.is_empty() {
                        break;
                    }
                    if out.len() >= MAX_ITEMS {
                        return self.fail("String.split result is too large");
                    }
                    let end = if sep.is_empty() {
                        1
                    } else {
                        crate::aot::find_units(
                            rest.len(),
                            |i| rest[i],
                            sep.len(),
                            |i| sep[i],
                            0,
                            false,
                        )
                        .min(rest.len())
                    };
                    out.push(self.utf16_string(&rest[..end]));
                    if self.failed() {
                        return U;
                    }
                    if end == rest.len() {
                        break;
                    }
                    rest = &rest[end + sep.len()..];
                }
                self.array(out)
            }
            "repeat" => {
                let n = self.number(arg(0)).trunc();
                if n < 0.
                    || n.is_infinite()
                    || (n as usize).saturating_mul(self.text(receiver).len()) > MAX_STRING
                {
                    return self.fail("Invalid String.repeat length");
                }
                let units = self.text_units(receiver);
                if units.is_empty() || n == 1. {
                    return receiver;
                }
                self.utf16_string(&units.repeat(n as usize))
            }
            "padStart" | "padEnd" => {
                let length = self.number(arg(0)) as usize;
                let source = self.text_units(receiver);
                let count = length.saturating_sub(source.len());
                if count == 0 {
                    return receiver;
                }
                let pattern = if arg(1) == U {
                    vec![32]
                } else {
                    self.text_units(arg(1))
                };
                if pattern.is_empty() {
                    return receiver;
                }
                if count > MAX_STRING {
                    return self.fail("Invalid padding length");
                }
                let pad = pattern.into_iter().cycle().take(count);
                let units = source.into_iter();
                let result = if key == "padStart" {
                    pad.chain(units).collect::<Vec<_>>()
                } else {
                    units.chain(pad).collect()
                };
                self.utf16_string(&result)
            }
            "startsWith" | "endsWith" | "includes" | "indexOf" | "lastIndexOf" => {
                let source = self.text_units(receiver);
                let query = self.text_units(arg(0));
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
                let source = self.text_units(receiver);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Image;

    #[test]
    fn repeat_and_trim_preserve_unpaired_surrogates() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let crab = vm.string("🦀".into());
        let high = vm.sequence(crab, "charAt", &[num(0.)]);
        let once = vm.sequence(high, "repeat", &[num(1.)]);
        assert_eq!(
            vm.sequence(once, "charCodeAt", &[num(0.)]),
            num(0xd83e as f64)
        );
        let twice = vm.sequence(high, "repeat", &[num(2.)]);
        assert_eq!(vm.text_units(twice), [0xd83e, 0xd83e]);

        let units = [0xfeff, 0x20, 0xd800, 0x85, 0xdc00, 0xa0];
        let text = vm.utf16_string(&units);
        for (key, expected) in [
            ("trim", &units[2..5]),
            ("trimStart", &units[2..]),
            ("trimEnd", &units[..5]),
        ] {
            let result = vm.sequence(text, key, &[]);
            assert_eq!(vm.text_units(result), expected);
        }
    }

    #[test]
    fn case_conversion_keeps_surrogates_and_contextual_mappings() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let text = vm.utf16_string(&[0xd800, 0xdf, 0x39f, 0x3a3, 0xdc00, 0xd83e, 0xdd80]);
        let upper = vm.sequence(text, "toUpperCase", &[]);
        assert_eq!(
            vm.text_units(upper),
            [0xd800, 83, 83, 0x39f, 0x3a3, 0xdc00, 0xd83e, 0xdd80]
        );
        let lower = vm.sequence(text, "toLowerCase", &[]);
        assert_eq!(
            vm.text_units(lower),
            [0xd800, 0xdf, 0x3bf, 0x3c2, 0xdc00, 0xd83e, 0xdd80]
        );
    }

    #[test]
    fn split_matches_utf16_units_even_inside_a_surrogate_pair() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let text = vm.string("🦀🦀".into());
        let high = vm.sequence(text, "charAt", &[num(0.)]);
        let parts = vm.sequence(text, "split", &[high, num(2.)]);
        let items = vm.items(parts).unwrap();
        assert_eq!(items.len(), 2);
        assert!(vm.text_units(items[0]).is_empty());
        assert_eq!(vm.text_units(items[1]), [0xdd80]);

        let text = vm.utf16_string(&[0xd800, 0xfffd, 0xd801, 0xfffd, 0xd801]);
        let sep = vm.utf16_string(&[0xfffd, 0xd801]);
        let parts = vm.sequence(text, "split", &[sep]);
        let items = vm.items(parts).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(vm.text_units(items[0]), [0xd800]);
        assert!(vm.text_units(items[1]).is_empty());
        assert!(vm.text_units(items[2]).is_empty());
    }
}
