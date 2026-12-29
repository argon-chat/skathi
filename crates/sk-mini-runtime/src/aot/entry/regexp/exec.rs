use super::{
    advance, calls, compile, dynamic, parts, publish, record, search, string, Calls, Header,
    InstancePtr, Match, NativeCell, OperationResult, RegExp, Words, ENTRY_COUNT, FULL_UNICODE,
    GLOBAL, STICKY, UNDEF,
};
use crate::aot::abi::{js, op, ty};
use crate::aot::{
    array::Array,
    entry::{numbers, objects, strings},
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
    if super::super::descriptors::frozen(c, re) {
        return Err("Cannot write lastIndex on a frozen RegExp.".into());
    }
    let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(re) else {
        return Err("Expected RegExp.".into());
    };
    o[3] = if let Ok(index) = i32::try_from(index) {
        enc_i32(index)
    } else {
        enc_f64(index as f64)
    };
    Ok(())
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
    indices: bool,
) -> Result<(Vec<u64>, u64), String> {
    let names = hit.named_groups().map(|(name, range)| {
        let index = range
            .as_ref()
            .and_then(|r| hit.captures.iter().position(|v| v.as_ref() == Some(r)));
        (name, index.map(|i| i + 1))
    });
    capture_values(c, s, hit.groups(), names, indices)
}

pub(super) fn capture_values<'a>(
    c: &mut Calls<'_>,
    s: &[u16],
    ranges: impl Iterator<Item = Option<std::ops::Range<usize>>>,
    names: impl Iterator<Item = (&'a str, Option<usize>)>,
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
        let value = index.map_or(UNDEF, |i| values[i]);
        field(c, groups, name, value)?;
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
    set_index(c, re, 0)?;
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

pub(super) fn run(c: &mut Calls<'_>, re: u64, input: u64, form: u32) -> Result<u64, String> {
    let o = regexp(c, re).ok_or("RegExp operation requires a regular expression receiver.")?;
    let flags = (o[7] >> 16) as u32 & 255;
    let indexed = flags & (GLOBAL | STICKY) != 0 && form != SEARCH;
    let all = form == MATCH && flags & GLOBAL != 0;
    let pattern = o[14];
    let start = if indexed && !all || form == PARTS {
        let index = numbers::coerce(c, o[3])? as usize;
        if indexed {
            index
        } else {
            0
        }
    } else {
        0
    };
    let regex = compile(&c.primitive_units(pattern)?, flags)?;
    let s = c.primitive_units(input)?;
    let found = search(&regex, flags, &s, start);
    if all && let Some(hit) = found {
        return collect_matches(c, re, &regex, flags, &s, hit.range);
    }
    if indexed {
        set_index(c, re, found.as_ref().map_or(0, Match::end))?;
    }
    finish(c, input, &s, found, flags, form)
}

fn finish(
    c: &mut Calls<'_>,
    input: u64,
    s: &[u16],
    found: Option<Match>,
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
                captures(c, s, &hit, indices)
            }),
            None => Ok(NULL),
        },
        _ => Err("Unknown AOT regular expression match form.".into()),
    }
}

fn match_all(c: &mut Calls<'_>, re: u64, input: u64, require_global: bool) -> Result<u64, String> {
    let o = regexp(c, re).ok_or("matchAll requires a regular expression.")?;
    let flags = (o[7] >> 16) as u32 & 255;
    let global = flags & GLOBAL != 0;
    if require_global && !global {
        return Err("String.matchAll requires the g flag.".into());
    }
    let mut copy = o.clone();
    copy[3] = enc_f64(
        numbers::number(c, o[3])?
            .trunc()
            .clamp(0., 9007199254740991.)
            .max(0.),
    );
    let matcher = publish(c, copy)?;
    strings::match_iterator(c, matcher, input, global, flags & FULL_UNICODE != 0)
}

pub(in crate::aot::entry) fn next_match(
    c: &mut Calls<'_>,
    re: u64,
    input: u64,
    unicode: bool,
) -> Result<Option<u64>, String> {
    let result = run(c, re, input, EXEC)?;
    if result == NULL {
        return Ok(None);
    }
    let first = match c.vm.native_cell(result) {
        Some(NativeCell::Array(items)) => items.elements().next().unwrap_or(UNDEF),
        _ => return Err("Expected RegExp.exec to return a match array.".into()),
    };
    if matches!(c.vm.native_cell(first),Some(NativeCell::String(s)) if s.len()==0) {
        let index = numbers::number(c, regexp(c, re).unwrap()[3])? as usize;
        let next = strings::advance(c, input, index, unicode)?;
        set_index(c, re, next)?;
    }
    Ok(Some(result))
}

pub(in crate::aot::entry) fn string_method(
    c: &mut Calls<'_>,
    id: u32,
    input: u64,
    pattern: u64,
) -> Result<u64, String> {
    if !matches!(pattern, UNDEF | NULL) {
        let symbol = match id {
            js::STRING_PROTO_MATCH => js::SYMBOL_MATCH,
            js::STRING_PROTO_MATCH_ALL => js::SYMBOL_MATCH_ALL,
            _ => js::SYMBOL_SEARCH,
        };
        let method = super::super::keyed::read(c, pattern, c.bindings.intrinsics[&symbol].bits)?;
        if !matches!(method, UNDEF | NULL) {
            if id == js::STRING_PROTO_MATCH_ALL
                && regexp(c, pattern).is_some_and(|o| o[7] & (u64::from(GLOBAL) << 16) == 0)
            {
                return Err("String.matchAll requires the g flag.".into());
            }
            return c.host_call(method, pattern, &[input]);
        }
    }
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
        js::STRING_PROTO_MATCH => run(c, re, input, MATCH),
        js::STRING_PROTO_MATCH_ALL => match_all(c, re, input, true),
        _ => run(c, re, input, SEARCH),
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
    let input = strings::text(c, first)?;
    match id {
        js::REG_EXP_PROTO_EXEC => run(c, receiver, input, EXEC),
        js::REG_EXP_PROTO_TEST => run(c, receiver, input, TEST),
        js::REG_EXP_PROTO_SYMBOL_MATCH => run(c, receiver, input, MATCH),
        js::REG_EXP_PROTO_SYMBOL_MATCH_ALL => match_all(c, receiver, input, false),
        js::REG_EXP_PROTO_SYMBOL_REPLACE => {
            super::replace_method(c, js::STRING_PROTO_REPLACE, input, &[receiver, second])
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
        finish(c, input, &s, found, flags, form)
    });
    answer(c, v)
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::REG_EXP_EXEC] = exec as *const ();
    slots[op::REG_EXP_MATCH_LITERAL_WITHOUT_OBJECT] = literal as *const ();
    slots[op::STRING_MATCH_REG_EXP] = by_string::<MATCH> as *const ();
    slots[op::STRING_SEARCH_REG_EXP] = by_string::<SEARCH> as *const ();
}
