use super::{
    advance, calls, compile, search, string, Calls, Header, InstancePtr, NativeCell,
    OperationResult, ENTRY_COUNT, GLOBAL, STICKY, UNDEF,
};
use crate::aot::abi::{js, op, ty};
use redjs::webapi::util::{dec_f64, enc_i32, NULL};
use regress::Match;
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
    groups: Option<&Match>,
    named: bool,
) {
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
            Some(b'&') => out.extend_from_slice(&input[hit.clone()]),
            Some(b'`') => out.extend_from_slice(&input[..hit.start]),
            Some(b'\'') => out.extend_from_slice(&input[hit.end..]),
            Some(b'0'..=b'9') => {
                let Some(captures) = groups else {
                    out.push(unit);
                    continue;
                };
                let mut n = digit(template[i]).unwrap();
                if let Some(second) = template.get(i + 1).and_then(|&ch| digit(ch)) {
                    let pair = n * 10 + second;
                    if pair != 0 && pair <= captures.captures.len() {
                        n = pair;
                        i += 1;
                    }
                }
                if n == 0 || n > captures.captures.len() {
                    out.push(unit);
                    continue;
                }
                if let Some(group) = captures.group(n) {
                    out.extend_from_slice(&input[group]);
                }
            }
            Some(b'<') if named => {
                let rest = &template[i + 1..];
                let Some(end) = rest.iter().position(|&x| x == b'>' as u16) else {
                    out.push(unit);
                    continue;
                };
                if let Some(captures) = groups
                    && let Ok(name) = String::from_utf16(&rest[..end])
                    && let Some((_, Some(group))) =
                        captures.named_groups().find(|(k, _)| *k == name)
                {
                    out.extend_from_slice(&input[group]);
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
}

fn callback(
    c: &mut Calls<'_>,
    function: u64,
    input: u64,
    s: &[u16],
    captures: &Match,
) -> Result<Vec<u16>, String> {
    let (mut args, groups) = super::exec::captures(c, s, captures, false)?;
    args.push(enc_i32(captures.start() as i32));
    args.push(input);
    if groups != UNDEF {
        args.push(groups);
    }
    let result = c.host_call(function, UNDEF, &args)?;
    let result = super::super::strings::text(c, result)?;
    c.primitive_units(result)
}
enum Replacement {
    Length,
    Template(Vec<u16>),
    Function(u64),
}

fn replace(
    c: &mut Calls<'_>,
    input: u64,
    pattern: u64,
    replacement: Replacement,
    hint: u32,
    require_global: bool,
) -> Result<u64, String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell(pattern) else {
        return Err("Expected an AOT regular expression for replacement.".into());
    };
    if Header::kind(o[0]) != ty::REG_EXP_OBJECT {
        return Err("Expected an AOT regular expression for replacement.".into());
    }
    let flags = (o[7] >> 16) as u32 & 255;
    let global = flags & GLOBAL != 0;
    let sticky = flags & STICKY != 0;
    if require_global && !global {
        return Err("String.replaceAll requires a global regular expression.".into());
    }
    let regex = compile(&c.primitive_units(o[14])?, flags)?;
    let s = c.primitive_units(input)?;
    let start = if sticky && !global {
        dec_f64(o[3]).ok_or("RegExp.lastIndex must be numeric in AOT.")? as usize
    } else {
        hint.saturating_sub(1) as usize
    };
    if global || sticky {
        let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(pattern) else {
            unreachable!()
        };
        o[3] = enc_i32(0);
    }
    let mut output = Vec::new();
    let mut previous = 0;
    let mut removed = 0;
    let mut position = start;
    while let Some(captures) = search(&regex, flags, &s, position) {
        let from = captures.start();
        let to = captures.end();
        if sticky && !global {
            let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(pattern) else {
                unreachable!()
            };
            o[3] = enc_i32(to as i32);
        }
        if !matches!(replacement, Replacement::Length) {
            output.extend_from_slice(&s[previous..from]);
        }
        match &replacement {
            Replacement::Length => removed += to - from,
            Replacement::Template(text) => expand(
                &mut output,
                text,
                &s,
                from..to,
                Some(&captures),
                captures.named_groups().next().is_some(),
            ),
            Replacement::Function(f) => output.extend(callback(c, *f, input, &s, &captures)?),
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

fn dispatch(
    c: &mut Calls<'_>,
    input: u64,
    search: u64,
    value: u64,
    all: bool,
) -> Result<u64, String> {
    let replacement = if c.callable(value) {
        Replacement::Function(value)
    } else {
        Replacement::Template(c.primitive_units(value)?)
    };
    if matches!(c.vm.native_cell(search), Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::REG_EXP_OBJECT)
    {
        return replace(c, input, search, replacement, 0, all);
    }
    let subject = c.primitive_units(input)?;
    let needle = c.primitive_units(search)?;
    let output = replace_literal(&subject, &needle, all, |out, hit| {
        match &replacement {
            Replacement::Template(text) => expand(out, text, &subject, hit, None, false),
            Replacement::Function(f) => {
                let offset = enc_i32(hit.start as i32);
                let matched = string(c, &needle)?;
                let result = c.host_call(*f, UNDEF, &[matched, offset, input])?;
                out.extend(c.primitive_units(result)?);
            }
            Replacement::Length => unreachable!(),
        }
        Ok(())
    })?;
    output.map_or(Ok(input), |units| string(c, &units))
}

pub(in super::super) fn replace_method(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
    args: &[u64],
) -> Result<u64, String> {
    if matches!(receiver, UNDEF | NULL) {
        return Err("String replacement requires a non-null receiver.".into());
    }
    let input = if matches!(c.vm.native_cell(receiver), Some(NativeCell::String(_))) {
        receiver
    } else {
        let units = c.primitive_units(receiver)?;
        string(c, &units)?
    };
    dispatch(
        c,
        input,
        args.first().copied().unwrap_or(UNDEF),
        args.get(1).copied().unwrap_or(UNDEF),
        id == js::STRING_PROTO_REPLACE_ALL,
    )
}

unsafe extern "sysv64" fn with_literal<const ALL: bool>(
    p: InstancePtr,
    input: u64,
    search: u64,
    replacement: u64,
) -> OperationResult {
    // SAFETY: all three strings stay live in the active stub until the result is published.
    let c = unsafe { calls(p) };
    let result = dispatch(c, input, search, replacement, ALL);
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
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
    let result = c
        .primitive_units(text)
        .and_then(|t| replace(c, input, re, Replacement::Template(t), hint, false));
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

unsafe extern "sysv64" fn length(
    p: InstancePtr,
    input: u64,
    re: u64,
    hint: u32,
) -> OperationResult {
    // SAFETY: the string and regular expression are rooted by the calling stub.
    let c = unsafe { calls(p) };
    let result = replace(c, input, re, Replacement::Length, hint, false);
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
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
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::STRING_REPLACE_STRING] = with_literal::<false> as *const ();
    slots[op::STRING_REPLACE_ALL_STRING] = with_literal::<true> as *const ();
    slots[op::STRING_REPLACE_REG_EXP] = generic::<false> as *const ();
    slots[op::STRING_REPLACE_ALL_REG_EXP] = generic::<true> as *const ();
    slots[op::STRING_REPLACE_REG_EXP_STRING] = with_text as *const ();
    slots[op::STRING_LENGTH_WITHOUT_MATCHES] = length as *const ();
    slots[op::STRING_REPLACE_REG_EXP_WITH_FUNCTION] = generic::<false> as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        entry::{tests, Instance},
        Image,
    };

    #[test]
    fn literal_replace_all_uses_nonoverlapping_utf16_boundaries() {
        let units = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        let run = |s: &str, needle: &str, replacement: &str| {
            let input = units(s);
            let template = units(replacement);
            replace_literal(&input, &units(needle), true, |out, hit| {
                expand(out, &template, &input, hit, None, false);
                Ok(())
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
            Some(&matched),
            true,
        );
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
