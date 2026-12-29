use super::{
    advance, calls, compile, exec, search, string, Calls, InstancePtr, OperationResult,
    ENTRY_COUNT, GLOBAL, STICKY, UNDEF,
};
use crate::aot::abi::{js, op};
use crate::aot::entry::{arrays, boxed, keyed, numbers, strings};
use redjs::webapi::util::{enc_i32, NULL};
use regress::Match;

enum Captures<'a, 'vm> {
    Literal,
    Native(&'a Match),
    Custom(&'a mut Calls<'vm>, &'a [u64], u64),
}

fn units(c: &mut Calls<'_>, value: u64) -> Result<Vec<u16>, String> {
    let text = strings::text(c, value)?;
    c.primitive_units(text)
}

fn digit(unit: u16) -> Option<usize> {
    unit.checked_sub(b'0' as u16)
        .filter(|&n| n < 10)
        .map(usize::from)
}

fn expand(
    out: &mut Vec<u16>,
    template: &[u16],
    input: &[u16],
    hit: std::ops::Range<usize>,
    mut groups: Captures<'_, '_>,
) -> Result<(), String> {
    let (count, named) = match &groups {
        Captures::Literal => (0, false),
        Captures::Native(hit) => (hit.captures.len(), hit.named_groups().next().is_some()),
        Captures::Custom(_, args, names) => (args.len() - 1, *names != UNDEF),
    };
    let mut i = 0;
    while i < template.len() {
        let unit = template[i];
        i += 1;
        if unit != b'$' as u16 || i == template.len() {
            out.push(unit);
            continue;
        }
        match u8::try_from(template[i]).ok() {
            Some(b'$') => out.push(unit),
            Some(b'&') => match &groups {
                Captures::Custom(c, args, _) => out.extend(c.primitive_units(args[0])?),
                _ => out.extend_from_slice(&input[hit.clone()]),
            },
            Some(b'`') => out.extend_from_slice(&input[..hit.start]),
            Some(b'\'') => out.extend_from_slice(&input[hit.end..]),
            Some(b'0'..=b'9') => {
                let mut n = digit(template[i]).unwrap();
                if let Some(second) = template.get(i + 1).and_then(|&ch| digit(ch)) {
                    let pair = n * 10 + second;
                    if pair != 0 && pair <= count {
                        n = pair;
                        i += 1;
                    }
                }
                if n == 0 || n > count {
                    out.push(unit);
                    continue;
                }
                match &groups {
                    Captures::Native(captures) => {
                        if let Some(group) = captures.group(n) {
                            out.extend_from_slice(&input[group]);
                        }
                    }
                    Captures::Custom(c, args, _) if args[n] != UNDEF => {
                        out.extend(c.primitive_units(args[n])?)
                    }
                    _ => {}
                }
            }
            Some(b'<') if named => {
                let rest = &template[i + 1..];
                let Some(end) = rest.iter().position(|&x| x == b'>' as u16) else {
                    out.push(unit);
                    continue;
                };
                match &mut groups {
                    Captures::Native(captures) => {
                        if let Ok(name) = String::from_utf16(&rest[..end])
                            && let Some((_, Some(group))) =
                                captures.named_groups().find(|(k, _)| *k == name)
                        {
                            out.extend_from_slice(&input[group]);
                        }
                    }
                    Captures::Custom(c, _, names) => {
                        let name = string(c, &rest[..end])?;
                        let value = keyed::read(c, *names, name)?;
                        if value != UNDEF {
                            out.extend(units(c, value)?);
                        }
                    }
                    Captures::Literal => unreachable!(),
                }
                i += end + 1;
            }
            _ => {
                out.push(unit);
                continue;
            }
        }
        i += 1;
    }
    Ok(())
}

fn callback(
    c: &mut Calls<'_>,
    function: u64,
    input: u64,
    start: usize,
    mut args: Vec<u64>,
    groups: u64,
) -> Result<Vec<u16>, String> {
    args.push(enc_i32(start as i32));
    args.push(input);
    if groups != UNDEF {
        args.push(groups);
    }
    let result = c.host_call(function, UNDEF, &args)?;
    units(c, result)
}

enum Replacement {
    Length,
    Template(Vec<u16>),
    Function(u64),
}

fn replacement(c: &mut Calls<'_>, value: u64) -> Result<Replacement, String> {
    if c.callable(value) {
        Ok(Replacement::Function(value))
    } else {
        Ok(Replacement::Template(units(c, value)?))
    }
}

fn custom(
    c: &mut Calls<'_>,
    input: u64,
    pattern: u64,
    replacement: Replacement,
    method: u64,
    global: bool,
    unicode: bool,
) -> Result<u64, String> {
    // Collect matches before invoking any replacer. A later exec can change earlier matches.
    let mut hits = Vec::new();
    let mut hit = exec::call_exec(c, pattern, input, method)?;
    while hit != NULL {
        hits.push(c.vm.native_cells.root(hit)?);
        if !global {
            break;
        }
        let matched = exec::match_text(c, hit)?;
        exec::advance_empty(c, pattern, input, matched, unicode)?;
        hit = exec::regexp_exec(c, pattern, input)?;
    }
    let s = c.primitive_units(input)?;
    let mut output = Vec::new();
    let mut previous = 0;
    for hit in hits {
        let len = arrays::access::length(c, hit.bits)?;
        let matched = exec::match_text(c, hit.bits)?;
        let size = arrays::access::length(c, matched)?;
        let mut roots = vec![c.vm.native_cells.root(matched)?];
        let index = super::get(c, hit.bits, "index")?;
        let start = (numbers::coerce(c, index)? as usize).min(s.len());
        let end = (start + size).min(s.len());
        for i in 1..len {
            let v = keyed::read(c, hit.bits, enc_i32(i as i32))?;
            let v = if v == UNDEF { v } else { strings::text(c, v)? };
            roots.push(c.vm.native_cells.root(v)?);
        }
        let args = roots.iter().map(|v| v.bits).collect::<Vec<_>>();
        let groups = super::get(c, hit.bits, "groups")?;
        let mut piece = Vec::new();
        match &replacement {
            Replacement::Length => {}
            Replacement::Function(f) => piece = callback(c, *f, input, start, args, groups)?,
            Replacement::Template(text) => {
                let names = if groups == UNDEF {
                    UNDEF
                } else {
                    boxed::object(c, groups)?
                };
                expand(
                    &mut piece,
                    text,
                    &s,
                    start..end,
                    Captures::Custom(c, &args, names),
                )?;
            }
        }
        if start >= previous {
            output.extend_from_slice(&s[previous..start]);
            output.extend(piece);
            previous = end;
        }
    }
    output.extend_from_slice(&s[previous..]);
    if matches!(replacement, Replacement::Length) {
        Ok(output.len() as u64)
    } else {
        string(c, &output)
    }
}

fn replace(
    c: &mut Calls<'_>,
    input: u64,
    pattern: u64,
    replacement: Replacement,
    hint: u32,
) -> Result<u64, String> {
    let names = super::get(c, pattern, "flags")?;
    let names = units(c, names)?;
    let global = names.contains(&(b'g' as u16));
    if global {
        exec::set_index(c, pattern, 0)?;
    }
    if let Some(method) = exec::custom_exec(c, pattern)? {
        let unicode = names.contains(&(b'u' as u16)) || names.contains(&(b'v' as u16));
        return custom(c, input, pattern, replacement, method, global, unicode);
    }
    let index = exec::last_index(c, pattern)?;
    let o = exec::regexp(c, pattern).ok_or("Expected a regular expression receiver.")?;
    let flags = (o[7] >> 16) as u32 & 255;
    let indexed = flags & (GLOBAL | STICKY) != 0;
    let source = c.primitive_units(o[14])?;
    let regex = compile(&source, flags)?;
    let s = c.primitive_units(input)?;
    let start = if indexed && !global {
        index
    } else {
        hint.saturating_sub(1) as usize
    };
    let mut output = Vec::new();
    let mut previous = 0;
    let mut removed = 0;
    let mut position = start;
    loop {
        let hit = search(&regex, flags, &s, position);
        if indexed && !global {
            exec::set_index(c, pattern, hit.as_ref().map_or(0, Match::end))?;
        }
        let Some(captures) = hit else { break };
        let from = captures.start();
        let to = captures.end();
        if !matches!(replacement, Replacement::Length) {
            output.extend_from_slice(&s[previous..from]);
        }
        match &replacement {
            Replacement::Length => removed += to - from,
            Replacement::Template(text) => {
                expand(&mut output, text, &s, from..to, Captures::Native(&captures))?
            }
            Replacement::Function(f) => {
                let (args, groups) = exec::captures(c, &s, &captures, &source, flags, false)?;
                output.extend(callback(c, *f, input, from, args, groups)?);
            }
        }
        previous = to;
        if !global {
            break;
        }
        position = if from == to {
            advance(&s, to, flags)
        } else {
            to
        };
    }
    if matches!(replacement, Replacement::Length) {
        return Ok((s.len() - removed) as u64);
    }
    if previous == 0 && output.is_empty() {
        return Ok(input);
    }
    output.extend_from_slice(&s[previous..]);
    string(c, &output)
}

fn replace_literal(
    input: &[u16],
    search: &[u16],
    all: bool,
    mut emit: impl FnMut(&mut Vec<u16>, std::ops::Range<usize>) -> Result<(), String>,
) -> Result<Option<Vec<u16>>, String> {
    let mut previous = 0;
    let mut start = 0;
    let mut output = Vec::new();
    loop {
        let next = if search.is_empty() {
            (start <= input.len()).then_some(start)
        } else {
            input[start..]
                .windows(search.len())
                .position(|w| w == search)
                .map(|i| start + i)
        };
        let Some(from) = next else {
            if start == 0 {
                return Ok(None);
            }
            break;
        };
        let to = from + search.len();
        output.extend_from_slice(&input[previous..from]);
        emit(&mut output, from..to)?;
        previous = to;
        if !all {
            break;
        }
        start = to + usize::from(search.is_empty());
    }
    output.extend_from_slice(&input[previous..]);
    Ok(Some(output))
}

pub(super) fn symbol_replace(
    c: &mut Calls<'_>,
    pattern: u64,
    input: u64,
    value: u64,
) -> Result<u64, String> {
    let input = c.vm.native_cells.root(input)?;
    let replacement = replacement(c, value)?;
    replace(c, input.bits, pattern, replacement, 0)
}

fn hook(c: &mut Calls<'_>, pattern: u64) -> Result<u64, String> {
    if matches!(pattern, UNDEF | NULL) {
        return Ok(UNDEF);
    }
    let method = keyed::read(c, pattern, c.bindings.intrinsics[&js::SYMBOL_REPLACE].bits)?;
    if matches!(method, UNDEF | NULL) {
        return Ok(UNDEF);
    }
    if !c.callable(method) {
        return Err("Symbol.replace must be callable.".into());
    }
    Ok(method)
}

fn dispatch(
    c: &mut Calls<'_>,
    receiver: u64,
    search: u64,
    value: u64,
    all: bool,
) -> Result<u64, String> {
    if matches!(receiver, UNDEF | NULL) {
        return Err("String replacement requires a non-null receiver.".into());
    }
    if all {
        super::require_global(c, search)?;
    }
    let method = hook(c, search)?;
    if method != UNDEF {
        return c.host_call(method, search, &[receiver, value]);
    }
    literal(c, receiver, search, value, all)
}

fn literal(
    c: &mut Calls<'_>,
    receiver: u64,
    search: u64,
    value: u64,
    all: bool,
) -> Result<u64, String> {
    let input = strings::text(c, receiver)?;
    let input = c.vm.native_cells.root(input)?;
    let subject = c.primitive_units(input.bits)?;
    let needle = units(c, search)?;
    let replacement = replacement(c, value)?;
    let output = replace_literal(&subject, &needle, all, |out, hit| {
        match &replacement {
            Replacement::Template(text) => expand(out, text, &subject, hit, Captures::Literal)?,
            Replacement::Function(f) => {
                let offset = enc_i32(hit.start as i32);
                let matched = string(c, &needle)?;
                let result = c.host_call(*f, UNDEF, &[matched, offset, input.bits])?;
                out.extend(units(c, result)?);
            }
            Replacement::Length => unreachable!(),
        }
        Ok(())
    })?;
    output.map_or(Ok(input.bits), |units| string(c, &units))
}

pub(in super::super) fn replace_method(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
    args: &[u64],
) -> Result<u64, String> {
    let all = match id {
        js::STRING_PROTO_REPLACE => false,
        js::STRING_PROTO_REPLACE_ALL => true,
        _ => return Err("Unknown string replacement method.".into()),
    };
    dispatch(
        c,
        receiver,
        args.first().copied().unwrap_or(UNDEF),
        args.get(1).copied().unwrap_or(UNDEF),
        all,
    )
}

fn with_hint(
    c: &mut Calls<'_>,
    input: u64,
    re: u64,
    text: Option<u64>,
    hint: u32,
) -> Result<u64, String> {
    let method = hook(c, re)?;
    if method == c.bindings.intrinsics[&js::REG_EXP_PROTO_SYMBOL_REPLACE].bits {
        let replacement = match text {
            Some(value) => Replacement::Template(units(c, value)?),
            None => Replacement::Length,
        };
        return replace(c, input, re, replacement, hint);
    }
    // StringLengthWithoutMatches elides the empty replacement and expects an unboxed length.
    let value = match text {
        Some(value) => value,
        None => string(c, &[])?,
    };
    let result = if method == UNDEF {
        literal(c, input, re, value, false)?
    } else {
        c.host_call(method, re, &[input, value])?
    };
    if text.is_none() {
        return Ok(arrays::access::length(c, result)? as u64);
    }
    Ok(result)
}

unsafe extern "sysv64" fn with_text(
    p: InstancePtr,
    input: u64,
    re: u64,
    text: u64,
    hint: u32,
) -> OperationResult {
    // SAFETY: the stub keeps all three operands live through allocation.
    let c = unsafe { calls(p) };
    let result = with_hint(c, input, re, Some(text), hint);
    exec::answer(c, result)
}

unsafe extern "sysv64" fn length(
    p: InstancePtr,
    input: u64,
    re: u64,
    hint: u32,
) -> OperationResult {
    // SAFETY: the string and regular expression are rooted by the calling stub.
    let c = unsafe { calls(p) };
    let result = with_hint(c, input, re, None, hint);
    exec::answer(c, result)
}

unsafe extern "sysv64" fn generic<const ALL: bool>(
    p: InstancePtr,
    input: u64,
    re: u64,
    value: u64,
) -> OperationResult {
    // SAFETY: the active frame keeps the callback live through nested image calls.
    let c = unsafe { calls(p) };
    let result = dispatch(c, input, re, value, ALL);
    exec::answer(c, result)
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::STRING_REPLACE_STRING] = generic::<false> as *const ();
    slots[op::STRING_REPLACE_ALL_STRING] = generic::<true> as *const ();
    slots[op::STRING_REPLACE_REG_EXP] = generic::<false> as *const ();
    slots[op::STRING_REPLACE_ALL_REG_EXP] = generic::<true> as *const ();
    slots[op::STRING_REPLACE_REG_EXP_STRING] = with_text as *const ();
    slots[op::STRING_LENGTH_WITHOUT_MATCHES] = length as *const ();
    slots[op::STRING_REPLACE_REG_EXP_WITH_FUNCTION] = generic::<false> as *const ();
}

#[cfg(test)]
mod tests {
    use super::super::check;
    use super::*;
    use crate::aot::{
        entry::{tests, Instance},
        Image,
    };

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn replace_coerces_sticky_indices_and_checks_writes() {
        check(
            r#"
            const log = [];
            const re = /a/y;
            re.lastIndex = "1";
            log.push("aa".replace(re, "x"), re.lastIndex);
            re.lastIndex = { valueOf() { log.push("index"); return 1; } };
            log.push("ab".replace(re, "x"), re.lastIndex);
            for (const pattern of [/a/g, /a/y]) {
                Object.defineProperty(pattern, "lastIndex", {writable: false});
                try { "a".replace(pattern, "x"); }
                catch (e) { log.push(e instanceof TypeError, pattern.lastIndex); }
            }
            const frozen = Object.freeze(/a/g);
            try { "b".replaceAll(frozen, "x"); }
            catch (e) { log.push(e instanceof TypeError); }
            globalThis.result = log.join("|");
            "#,
            "ax|2|index|ab|0|true|0|true|0|true",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn replace_dispatches_hooks_before_converting_operands_and_results() {
        check(
            r#"
            const log = [];
            const receiver = { toString() { log.push("input"); return "aa"; } };
            const replacement = { toString() { log.push("value"); return "x"; } };
            const needle = { toString() { log.push("search"); return "a"; } };
            const hook = { [Symbol.replace](s, t) {
                return this === hook && s === receiver && t === replacement;
            }};
            log.push(String.prototype.replace.call(receiver, hook, replacement));
            log.push(String.prototype.replaceAll.call(receiver, needle, replacement));
            log.push("a".replace("a", () => replacement));
            const re = /a/;
            re[Symbol.replace] = () => "override";
            log.push("a".replace(re, "x"));
            try { "a".replaceAll(re, replacement); }
            catch (e) { log.push(e instanceof TypeError); }
            re[Symbol.replace] = null;
            log.push("/a/".replace(re, "fallback"));
            globalThis.result = log.join("|");
            "#,
            "true|input|search|value|xx|value|x|override|true|fallback",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn replace_collects_overridden_exec_results_before_callbacks() {
        check(
            r#"
            const log = [];
            const re = /a/g;
            let calls = 0;
            re.exec = () => {
                log.push("exec");
                if (calls++ > 0) return null;
                return {0: "Z", 1: "A", length: 2, groups: {x: "B"}, index: 1};
            };
            log.push("abc".replace(re, "$&$1$<x>"));
            calls = 0;
            log.push("abc".replace(re, (m, n, i, s, groups) => {
                log.push([m, n, i, s, groups.x].join(""));
                return { toString() { return "x"; } };
            }));
            globalThis.result = log.join("|");
            "#,
            "exec|exec|aZABc|exec|exec|ZA1abcB|axc",
        );
    }

    #[test]
    fn literal_replace_all_uses_nonoverlapping_utf16_boundaries() {
        let units = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        let run = |s: &str, needle: &str, replacement: &str| {
            let input = units(s);
            let template = units(replacement);
            replace_literal(&input, &units(needle), true, |out, hit| {
                expand(out, &template, &input, hit, Captures::Literal)
            })
            .unwrap()
        };
        assert_eq!(run("ab", ".", "x"), None);
        assert_eq!(run("aaaaa", "aa", "!"), Some(units("!!a")));
        assert_eq!(run("ab", "", "."), Some(units(".a.b.")));
        assert_eq!(run("🦀", "", "."), Some(vec![46, 0xd83e, 46, 0xdd80, 46]));
        assert_eq!(run("a.b", ".", "$$:$&:$1"), Some(units("a$:.:$1b")));
    }

    #[test]
    fn templates_distinguish_missing_and_nonparticipating_groups() {
        let subject = "x🦀Ay".encode_utf16().collect::<Vec<_>>();
        let regex = regress::Regex::new("(?<letter>A)(B)?").unwrap();
        let matched = search(&regex, 0, &subject, 0).unwrap();
        let template = "$$:$&:$1:$2:$3:$0:$01:$12:$<letter>:$<missing>:$`:$'";
        let mut out = Vec::new();
        expand(
            &mut out,
            &template.encode_utf16().collect::<Vec<_>>(),
            &subject,
            3..4,
            Captures::Native(&matched),
        )
        .unwrap();
        assert_eq!(
            String::from_utf16(&out).unwrap(),
            "$:A:A::$3:$0:A:A2:A::x🦀:y"
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn image_replaces_groups_calls_functions_and_counts_remaining_utf16_units() {
        let bytes = tests::compile(
            r#"
            const capitals = /\B([A-Z])/g;
            const dash = /-\w/g;
            globalThis.single = (s: unknown) => typeof s === "string" && s.replace(".", "[$&]$1");
            globalThis.every = (s: unknown) => typeof s === "string" && s.replaceAll(".", "[$&]$1");
            globalThis.offsets = (s: unknown) => typeof s === "string" && s.replaceAll("x", (_part, index) => index === 2 ? "A" : "B");
            globalThis.hyphens = (s: unknown) => typeof s === "string" && s.replace(capitals, "-$1");
            globalThis.camel = (s: unknown) => typeof s === "string" && s.replace(dash, c => c.slice(1).toUpperCase());
            globalThis.count = (s: unknown) => typeof s === "string" ? s.replace(/[ae]/g, "").length : -1;
            globalThis.empty = (s: unknown) => typeof s === "string" && s.replace(/(?:)/gu, ".");
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        assert!([594, 595, 598, 599, 600]
            .into_iter()
            .all(|slot| image.uses(slot)));
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: all probes are synchronous and the replacer only calls string intrinsics.
        unsafe {
            m.evaluate(1).unwrap();
            for (method, input, expected) in [
                ("single", "a.b.c", "a[.]$1b.c"),
                ("every", "a.b.c", "a[.]$1b[.]$1c"),
                ("offsets", "🦀x-x", "🦀A-B"),
                ("hyphens", "BorderTopColor", "Border-Top-Color"),
                ("hyphens", "unchanged", "unchanged"),
                ("camel", "header-font-size", "headerFontSize"),
                ("empty", "a🦀", ".a.🦀."),
            ] {
                let f = m.global(method).unwrap();
                let input = m.string(input).unwrap();
                let output = m.call(&f, &[input]).unwrap();
                m.collect(true);
                assert_eq!(m.text(&output).unwrap(), expected);
            }
            let count = m.global("count").unwrap();
            let input = m.string("a🦀ex").unwrap();
            assert_eq!(m.call(&count, &[input]).unwrap().as_number(), Some(3.));
        }
    }
}
