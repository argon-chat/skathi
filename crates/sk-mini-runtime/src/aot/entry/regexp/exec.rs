use super::{
    advance, calls, compile, dynamic, get, parts, record, search, string, Calls, Header,
    InstancePtr, Match, NativeCell, OperationResult, RegExp, Words, ENTRY_COUNT, GLOBAL, STICKY,
    UNDEF,
};
use crate::aot::abi::{builtin, js, op, ty};
use crate::aot::{
    array::Array,
    entry::{classes, keyed, numbers, objects, proxy, strings},
};
use redjs::webapi::util::{enc_bool, enc_f64, enc_i32, NULL};

pub(super) const TEST: u32 = 0;
pub(super) const EXEC: u32 = 1;
pub(super) const SEARCH: u32 = 2;
pub(super) const MATCH: u32 = 3;
pub(super) const PARTS: u32 = 4;
const INDICES: u32 = 1;

pub(super) fn regexp<'a>(c: &'a Calls<'_>, value: u64) -> Option<&'a Words> {
    match c.vm.native_cell(value) {
        Some(NativeCell::Object(o))
            if o.len() == 17 && Header::kind(o[0]) == ty::REG_EXP_OBJECT =>
        {
            Some(o)
        }
        _ => None,
    }
}

pub(super) fn set_index(c: &mut Calls<'_>, re: u64, index: usize) -> Result<(), String> {
    let key = c.layout.intern(&c.image, "lastIndex")?;
    objects::put(c, re, key, enc_f64(index as f64))
}

pub(super) fn last_index(c: &mut Calls<'_>, re: u64) -> Result<usize, String> {
    let value = get(c, re, "lastIndex")?;
    let index = numbers::coerce(c, value)?;
    Ok((index as usize).min(9_007_199_254_740_991))
}

fn array(c: &mut Calls<'_>, items: &[u64]) -> Result<u64, String> {
    Ok(c.vm
        .alloc_native(NativeCell::Array(Array::new(items)?))?
        .bits)
}

fn field(c: &mut Calls<'_>, object: u64, key: &str, value: u64) -> Result<(), String> {
    let key = c.layout.intern(&c.image, key)?;
    objects::store(c, object, key, value)
}

pub(super) fn captures(
    c: &mut Calls<'_>,
    s: &[u16],
    hit: &Match,
    source: &[u16],
    flags: u32,
    indices: bool,
) -> Result<(Vec<u64>, u64), String> {
    let names = if hit.named_groups().next().is_some() {
        parts::named_indices(source, flags, hit.captures.len() + 1, |i| {
            hit.group(i).is_some()
        })
    } else {
        Vec::new()
    };
    capture_values(c, s, hit.groups(), &names, indices)
}

pub(super) fn capture_values(
    c: &mut Calls<'_>,
    s: &[u16],
    ranges: impl Iterator<Item = Option<std::ops::Range<usize>>>,
    names: &[(String, usize)],
    indices: bool,
) -> Result<(Vec<u64>, u64), String> {
    let mut values = Vec::with_capacity(ranges.size_hint().0);
    for range in ranges {
        let v = match range {
            None => UNDEF,
            Some(r) if indices => array(c, &[enc_i32(r.start as i32), enc_i32(r.end as i32)])?,
            Some(r) => string(c, &s[r])?,
        };
        values.push(v);
    }
    let mut groups = UNDEF;
    for (name, index) in names {
        if groups == UNDEF {
            groups = c.new_object(NULL)?;
        }
        field(c, groups, name, values[*index])?;
    }
    Ok((values, groups))
}

pub(super) fn result(
    c: &mut Calls<'_>,
    input: u64,
    start: usize,
    flags: u32,
    collect: impl Fn(&mut Calls<'_>, bool) -> Result<(Vec<u64>, u64), String>,
) -> Result<u64, String> {
    let (items, groups) = collect(c, false)?;
    let result = array(c, &items)?;
    field(c, result, "index", enc_i32(start as i32))?;
    field(c, result, "input", input)?;
    field(c, result, "groups", groups)?;
    if flags & INDICES != 0 {
        let (items, groups) = collect(c, true)?;
        let indices = array(c, &items)?;
        field(c, indices, "groups", groups)?;
        field(c, result, "indices", indices)?;
    }
    Ok(result)
}

pub(super) fn collect_matches(
    c: &mut Calls<'_>,
    re: u64,
    regex: &regress::Regex,
    flags: u32,
    s: &[u16],
    first: std::ops::Range<usize>,
) -> Result<u64, String> {
    if re != 0 {
        set_index(c, re, 0)?;
    }
    let mut items = Vec::new();
    let mut range = first;
    loop {
        let start = if range.is_empty() {
            advance(s, range.end, flags)
        } else {
            range.end
        };
        items.push(string(c, &s[range])?);
        let Some(hit) = search(regex, flags, s, start) else {
            break;
        };
        range = hit.range;
    }
    array(c, &items)
}

pub(super) fn custom_exec(c: &mut Calls<'_>, re: u64) -> Result<Option<u64>, String> {
    let method = get(c, re, "exec")?;
    if c.callable(method) && method != c.bindings.intrinsics[&js::REG_EXP_PROTO_EXEC].bits {
        return Ok(Some(method));
    }
    regexp(c, re).ok_or("RegExp operation requires a regular expression receiver.")?;
    Ok(None)
}

pub(super) fn call_exec(
    c: &mut Calls<'_>,
    re: u64,
    input: u64,
    method: u64,
) -> Result<u64, String> {
    let result = c.host_call(method, re, &[input])?;
    if result != NULL && !numbers::is_object(c, result) {
        return Err("RegExp exec must return an object or null.".into());
    }
    Ok(result)
}

pub(super) fn regexp_exec(c: &mut Calls<'_>, re: u64, input: u64) -> Result<u64, String> {
    match custom_exec(c, re)? {
        Some(method) => call_exec(c, re, input, method),
        None => run(c, re, input, EXEC),
    }
}

pub(super) fn match_text(c: &mut Calls<'_>, result: u64) -> Result<u64, String> {
    let value = get(c, result, "0")?;
    strings::text(c, value)
}

pub(super) fn advance_empty(
    c: &mut Calls<'_>,
    re: u64,
    input: u64,
    matched: u64,
    unicode: bool,
) -> Result<(), String> {
    if matches!(c.vm.native_cell(matched), Some(NativeCell::String(s)) if s.len()==0) {
        let index = last_index(c, re)?;
        let next = strings::advance(c, input, index, unicode)?;
        set_index(c, re, next)?;
    }
    Ok(())
}

fn match_string(c: &mut Calls<'_>, re: u64, input: u64) -> Result<u64, String> {
    let flags = get(c, re, "flags")?;
    let flags = strings::text(c, flags)?;
    let flags = c.primitive_units(flags)?;
    if !flags.contains(&u16::from(b'g')) {
        return regexp_exec(c, re, input);
    }
    let unicode = flags.contains(&u16::from(b'u')) || flags.contains(&u16::from(b'v'));
    set_index(c, re, 0)?;
    let mut result = match custom_exec(c, re)? {
        Some(method) => call_exec(c, re, input, method)?,
        None => return native(c, re, input, MATCH),
    };
    let mut items = Vec::new();
    while result != NULL {
        let matched = match_text(c, result)?;
        items.push(c.vm.native_cells.root(matched)?);
        advance_empty(c, re, input, matched, unicode)?;
        result = regexp_exec(c, re, input)?;
    }
    if items.is_empty() {
        return Ok(NULL);
    }
    array(c, &items.iter().map(|v| v.bits).collect::<Vec<_>>())
}

fn search_string(c: &mut Calls<'_>, re: u64, input: u64) -> Result<u64, String> {
    let key = c.layout.intern(&c.image, "lastIndex")?;
    let previous = objects::get(c, re, key)?.unwrap_or(UNDEF);
    let previous = c.vm.native_cells.root(previous)?;
    if !c.equal(previous.bits, enc_i32(0), true) {
        set_index(c, re, 0)?;
    }
    let result = regexp_exec(c, re, input)?;
    let result = c.vm.native_cells.root(result)?;
    let current = objects::get(c, re, key)?.unwrap_or(UNDEF);
    if !c.equal(current, previous.bits, true) {
        objects::put(c, re, key, previous.bits)?;
    }
    if result.bits == NULL {
        return Ok(enc_i32(-1));
    }
    get(c, result.bits, "index")
}

pub(super) fn run(c: &mut Calls<'_>, re: u64, input: u64, form: u32) -> Result<u64, String> {
    match form {
        TEST => {
            if let Some(method) = custom_exec(c, re)? {
                return Ok(enc_bool(call_exec(c, re, input, method)? != NULL));
            }
        }
        SEARCH => return search_string(c, re, input),
        MATCH => return match_string(c, re, input),
        _ => {}
    }
    native(c, re, input, form)
}

fn native(c: &mut Calls<'_>, re: u64, input: u64, form: u32) -> Result<u64, String> {
    let index = last_index(c, re)?;
    // Converting lastIndex can call compile() and replace both the source and the flags.
    let o = regexp(c, re).ok_or("RegExp operation requires a regular expression receiver.")?;
    let flags = (o[7] >> 16) as u32 & 255;
    let indexed = flags & (GLOBAL | STICKY) != 0;
    let all = form == MATCH && flags & GLOBAL != 0;
    let start = if indexed { index } else { 0 };
    let pattern = c.primitive_units(o[14])?;
    let regex = compile(&pattern, flags)?;
    let s = c.primitive_units(input)?;
    let found = search(&regex, flags, &s, start);
    if all && let Some(hit) = found {
        return collect_matches(c, re, &regex, flags, &s, hit.range);
    }
    if indexed {
        set_index(c, re, found.as_ref().map_or(0, Match::end))?;
    }
    finish(c, input, &s, found, &pattern, flags, form)
}

fn finish(
    c: &mut Calls<'_>,
    input: u64,
    s: &[u16],
    found: Option<Match>,
    pattern: &[u16],
    flags: u32,
    form: u32,
) -> Result<u64, String> {
    match form {
        TEST => Ok(enc_bool(found.is_some())),
        PARTS => {
            if let Some(hit) = &found {
                parts::write(c.layout.regexp_output(hit.captures.len() + 1), hit);
            }
            Ok(enc_bool(found.is_some()))
        }
        SEARCH => Ok(enc_i32(found.map_or(-1, |hit| hit.start() as i32))),
        EXEC | MATCH => match found {
            Some(hit) => result(c, input, hit.start(), flags, |c, indices| {
                captures(c, s, &hit, pattern, flags, indices)
            }),
            None => Ok(NULL),
        },
        _ => Err("Unknown AOT regular expression match form.".into()),
    }
}

fn match_all(c: &mut Calls<'_>, re: u64, input: u64) -> Result<u64, String> {
    let mut ctor = c.bindings.intrinsics[&builtin::RegExp.id].bits;
    let constructor = get(c, re, "constructor")?;
    if constructor != UNDEF {
        if !numbers::is_object(c, constructor) {
            return Err("Expected a matchAll constructor object.".into());
        }
        let species = keyed::read(
            c,
            constructor,
            c.bindings.intrinsics[&js::SYMBOL_SPECIES].bits,
        )?;
        if !matches!(species, NULL | UNDEF) {
            if !proxy::constructible(c, species) {
                return Err("RegExp species must be a constructor.".into());
            }
            ctor = species;
        }
    }
    let ctor = c.vm.native_cells.root(ctor)?;
    let value = get(c, re, "flags")?;
    let flags = strings::text(c, value)?;
    let flags = c.vm.native_cells.root(flags)?;
    let matcher = classes::construct(c, ctor.bits, ctor.bits, &[re, flags.bits])?;
    let matcher = c.vm.native_cells.root(matcher)?;
    let index = last_index(c, re)?;
    set_index(c, matcher.bits, index)?;
    let flags = c.primitive_units(flags.bits)?;
    let global = flags.contains(&u16::from(b'g'));
    let unicode = flags.contains(&u16::from(b'u')) || flags.contains(&u16::from(b'v'));
    strings::match_iterator(c, matcher.bits, input, global, unicode)
}

pub(in crate::aot::entry) fn next_match(
    c: &mut Calls<'_>,
    re: u64,
    input: u64,
    flags: i32,
) -> Result<Option<u64>, String> {
    let result = regexp_exec(c, re, input)?;
    if result == NULL {
        return Ok(None);
    }
    let result = c.vm.native_cells.root(result)?;
    if flags & 1 != 0 {
        let first = match_text(c, result.bits)?;
        advance_empty(c, re, input, first, flags & 2 != 0)?;
    }
    Ok(Some(result.bits))
}

pub(in crate::aot::entry) fn string_method(
    c: &mut Calls<'_>,
    id: u32,
    input: u64,
    pattern: u64,
) -> Result<u64, String> {
    if !matches!(pattern, UNDEF | NULL) {
        if id == js::STRING_PROTO_MATCH_ALL {
            super::require_global(c, pattern)?;
        }
        let symbol = match id {
            js::STRING_PROTO_MATCH => js::SYMBOL_MATCH,
            js::STRING_PROTO_MATCH_ALL => js::SYMBOL_MATCH_ALL,
            _ => js::SYMBOL_SEARCH,
        };
        let method = keyed::read(c, pattern, c.bindings.intrinsics[&symbol].bits)?;
        if !matches!(method, UNDEF | NULL) {
            return c.host_call(method, pattern, &[input]);
        }
    }
    let input = strings::text(c, input)?;
    let input = c.vm.native_cells.root(input)?;
    let re = dynamic(
        c,
        pattern,
        if id == js::STRING_PROTO_MATCH_ALL {
            GLOBAL
        } else {
            0
        },
    )?;
    match id {
        js::STRING_PROTO_MATCH => run(c, re, input.bits, MATCH),
        js::STRING_PROTO_MATCH_ALL => match_all(c, re, input.bits),
        _ => run(c, re, input.bits, SEARCH),
    }
}

pub(in crate::aot::entry) fn method(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
    args: &[u64],
) -> Result<u64, String> {
    let first = args.first().copied().unwrap_or(UNDEF);
    let second = args.get(1).copied().unwrap_or(UNDEF);
    match id {
        js::REG_EXP_ESCAPE => return super::escape::escape(c, first),
        js::REG_EXP_PROTO_COMPILE => {
            if regexp(c, receiver).is_none() {
                return Err("RegExp.compile requires a regular expression receiver.".into());
            }
            if regexp(c, first).is_some() && second != UNDEF {
                return Err("Do not supply flags when compiling another RegExp.".into());
            }
            let new = RegExp::constructor(c, args)?;
            let replacement = regexp(c, new).unwrap().to_vec();
            set_index(c, receiver, 0)?;
            let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(receiver) else {
                unreachable!()
            };
            o[4..].copy_from_slice(&replacement[4..]);
            // The receiver may lack space for the flat program's inline probes.
            o[7] = (o[7] & !255) | super::NOT_COMPILED;
            o[9] = 0;
            o[12] = 0;
            // Held literal stubs must guard their original capture count after compile().
            c.layout.words[c.layout.base + 0x38 / 8] |= 1 << 48;
            c.vm.native_store(receiver);
            return Ok(receiver);
        }
        js::REG_EXP_PROTO_TO_STRING => {
            let mut out = vec![47];
            for name in ["source", "flags"] {
                let key = c.layout.intern(&c.image, name)?;
                let value = objects::get(c, receiver, key)?.unwrap_or(UNDEF);
                let text = strings::text(c, value)?;
                out.extend(c.primitive_units(text)?);
                if name == "source" {
                    out.push(47);
                }
            }
            return strings::emit(c, out);
        }
        _ => {}
    }
    if !numbers::is_object(c, receiver)
        || (id == js::REG_EXP_PROTO_EXEC && regexp(c, receiver).is_none())
    {
        return Err("Invalid receiver for RegExp method.".into());
    }
    let text = strings::text(c, first)?;
    let hold = c.vm.native_cells.root(text)?;
    let input = hold.bits;
    match id {
        js::REG_EXP_PROTO_EXEC => run(c, receiver, input, EXEC),
        js::REG_EXP_PROTO_TEST => run(c, receiver, input, TEST),
        js::REG_EXP_PROTO_SYMBOL_MATCH => run(c, receiver, input, MATCH),
        js::REG_EXP_PROTO_SYMBOL_MATCH_ALL => match_all(c, receiver, input),
        js::REG_EXP_PROTO_SYMBOL_REPLACE => {
            super::replace::symbol_replace(c, receiver, input, second)
        }
        js::REG_EXP_PROTO_SYMBOL_SEARCH => run(c, receiver, input, SEARCH),
        js::REG_EXP_PROTO_SYMBOL_SPLIT => {
            let limit = if second == UNDEF {
                u32::MAX
            } else {
                numbers::number(c, second)?.trunc().rem_euclid(4294967296.) as u32
            };
            super::split(c, input, receiver, limit)?
                .ok_or_else(|| "RegExp split requires a regular expression.".into())
        }
        _ => Err("Unknown RegExp method.".into()),
    }
}

pub(super) fn answer(c: &mut Calls<'_>, v: Result<u64, String>) -> OperationResult {
    OperationResult {
        value: v.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

unsafe extern "sysv64" fn exec(p: InstancePtr, re: u64, input: u64) -> OperationResult {
    // SAFETY: all operands are live in the dispatching AOT frame.
    let c = unsafe { calls(p) };
    let v = run(c, re, input, EXEC);
    answer(c, v)
}

unsafe extern "sysv64" fn by_string<const FORM: u32>(
    p: InstancePtr,
    input: u64,
    re: u64,
) -> OperationResult {
    // SAFETY: the string builtins pass the live receiver before the RegExp operand.
    let c = unsafe { calls(p) };
    let v = run(c, re, input, FORM);
    answer(c, v)
}

unsafe extern "sysv64" fn literal(
    p: InstancePtr,
    input: u64,
    id: u32,
    form: u32,
) -> OperationResult {
    // SAFETY: the image owns the literal record and keeps the subject rooted.
    let c = unsafe { calls(p) };
    let v = record(c, id).and_then(|(source, flags, _)| {
        let s = c.primitive_units(input)?;
        let found = search(&compile(&source, flags)?, flags, &s, 0);
        finish(c, input, &s, found, &source, flags, form)
    });
    answer(c, v)
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::REG_EXP_EXEC] = exec as *const ();
    slots[op::REG_EXP_MATCH_LITERAL_WITHOUT_OBJECT] = literal as *const ();
    slots[op::STRING_MATCH_REG_EXP] = by_string::<MATCH> as *const ();
    slots[op::STRING_SEARCH_REG_EXP] = by_string::<SEARCH> as *const ();
}

#[cfg(test)]
mod tests {
    use super::super::check;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn exec_reloads_compiled_matcher_and_checks_last_index() {
        check(
            r#"
            const log = [];
            const re = /a/g;
            re.lastIndex = { valueOf() { re.compile("b", "y"); return 0; } };
            log.push(re.exec("b")[0], re.lastIndex);
            const readonly = /a/g;
            Object.defineProperty(readonly, "lastIndex", { writable: false });
            for (const text of ["a", "b"]) {
                try { readonly.exec(text); }
                catch (e) { log.push(e instanceof TypeError, readonly.lastIndex); }
            }
            const rx = /x/g;
            rx.lastIndex = { valueOf() { log.push("valueOf"); return 1.8; } };
            const iter = "xx".matchAll(rx);
            log.push("created", iter.next().value.index, typeof rx.lastIndex);
            globalThis.result = log.join("|");
            "#,
            "b|1|true|0|true|0|valueOf|created|1|object",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn match_all_executes_the_species_matcher_and_advances_empty_results() {
        check(
            r#"
            const log = [];
            const pattern = /a/gu;
            function Matcher(re, flags) {
                log.push(re === pattern, flags);
                return {
                    exec(s) {
                        log.push(s, this.lastIndex);
                        return this.lastIndex ? null : {0: ""};
                    }
                };
            }
            pattern.constructor = { [Symbol.species]: Matcher };
            const iter = "🦀".matchAll(pattern);
            log.push(iter.next().value[0] === "", iter.next().done);
            globalThis.result = log.join("|");
            "#,
            "true|gu|🦀|0|🦀|2|true|true",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn equal_capture_ranges_keep_distinct_named_index_pairs() {
        check(
            r#"
            function probe(pattern) {
                const match = new RegExp(pattern, "d").exec("x");
                const indices = match.indices;
                indices.groups.b[1] = 4;
                return [indices[1][1], indices[2][1], indices.groups.a === indices[1],
                    indices.groups.b === indices[2], indices.groups.c === undefined].join("|");
            }
            globalThis.result = probe("(?<a>(?<b>x))(?<c>y)?");
            "#,
            "1|4|true|true|true",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn test_match_and_search_dispatch_exec_and_reject_primitives() {
        check(
            r#"
            const re = /a/;
            re.exec = () => null;
            const log = [re.test("a"), "a".match(re) === null, "a".search(re)];
            re.lastIndex = 5;
            re.exec = function (s) {
                log.push(this === re, this.lastIndex, s);
                this.lastIndex = 2;
                return {0: "Z", index: 7};
            };
            log.push("b".search(re), re.lastIndex);
            log.push(RegExp.prototype.exec.call(re,"a")[0]);
            re.exec = () => false;
            try { re.test("a"); } catch (e) { log.push(e instanceof TypeError); }
            const global = /a/g;
            let count = 0;
            global.exec = () => count++ ? null : {0: "custom"};
            log.push("a".match(global).join(), count);
            globalThis.result = log.join("|");
            "#,
            "false|true|-1|true|0|b|7|5|a|true|custom|2",
        );
    }
}
