use super::{
    descriptors, keyed, numbers, objects, operations::calls, strings, Calls, Header, NativeCell,
    OperationResult, RuntimeTable, ENTRY_COUNT,
};
use crate::aot::abi::{builtin, js, op};
use crate::aot::{cell::Words, string::FlatString, word};
use redjs::webapi::util::{enc_bool, enc_i32, NULL, UNDEF};
use regress::{Flags, Match, Regex};
mod escape;
mod exec;
mod parts;
pub(super) use exec::{method, next_match, string_method};
mod replace;
mod split;
pub(super) use replace::replace_method;
pub(super) use split::split;

type InstancePtr = *const *const RuntimeTable;
const RECORDS: usize = 18;
const FLAGS: &str = "dgimsuvy";
const FLAG_NAMES: [&str; 8] = [
    "hasIndices",
    "global",
    "ignoreCase",
    "multiline",
    "dotAll",
    "unicode",
    "unicodeSets",
    "sticky",
];
const GLOBAL: u32 = 2;
const IGNORE_CASE: u32 = 4;
const MULTILINE: u32 = 8;
const DOT_ALL: u32 = 16;
const UNICODE: u32 = 32;
const UNICODE_SETS: u32 = 64;
const STICKY: u32 = 128;
const BYTE_CODE: u64 = 2;
const NOT_COMPILED: u64 = 5;
const PROTOTYPE: u32 = js::REG_EXP_PROTOTYPE;

fn record(c: &Calls<'_>, id: u32) -> Result<(Vec<u16>, u32, u64), String> {
    let record = c
        .image
        .section(RECORDS)
        .and_then(|b| b.chunks_exact(32).nth(id as usize))
        .ok_or("Unknown AOT regular expression record.")?;
    let (bytes, wide) = c
        .image
        .text_by_id(word(record, 0))
        .ok_or("Invalid AOT regular expression text.")?;
    let pattern: Vec<u16> = if wide {
        bytes
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect()
    } else {
        bytes.iter().copied().map(u16::from).collect()
    };
    let flags = word(record, 28) & 255;
    let metadata = if record[30] & 3 == 3 {
        // NoMetadata literals still need their capture count for frame copies.
        capture_layout(&pattern, flags, |_, _| {}) as u64
    } else {
        u64::from(word(record, 16)) | (u64::from(word(record, 20)) << 32)
    };
    Ok((pattern, flags, metadata))
}

fn literal(c: &mut Calls<'_>, id: u32, flags: u32) -> Result<u64, String> {
    let (source, _, metadata) = record(c, id)?;
    create(c, &source, flags, metadata)
}

fn create(c: &mut Calls<'_>, source: &[u16], flags: u32, metadata: u64) -> Result<u64, String> {
    let pattern = FlatString::from_utf16(Header::string(), source.iter().copied());
    let flags = flags & 255;
    let text = FLAGS
        .chars()
        .enumerate()
        .filter_map(|(i, f)| (flags & (1 << i) != 0).then_some(f))
        .collect::<String>();
    let flat = flags & (GLOBAL | STICKY) == 0
        && metadata as u32 <= 15
        && (c.image.uses(op::REG_EXP_MATCH_FLAT_PROGRAM8)
            || c.image.uses(op::REG_EXP_MATCH_FLAT_PROGRAM16));
    // The stub probes FlatProgram::firstWholeTextSlot before calling the matcher.
    let mut o = Words::with_capacity(17, if flat { 0x3a0 / 8 } else { 17 });
    o[0] = Header::regexp().bits();
    o[3] = enc_i32(0);
    o[5] = pattern.implementation();
    o[7] = (if flat { BYTE_CODE } else { NOT_COMPILED }) | (u64::from(flags) << 16);
    o[8] = metadata;
    o[14] = c.vm.alloc_native(NativeCell::String(pattern))?.bits;
    o[15] = c.vm.alloc_native(NativeCell::string(&text))?.bits;
    let escaped = escape::source(source);
    o[16] = if escaped == source {
        o[14]
    } else {
        string(c, &escaped)?
    };
    publish(c, o)
}

fn publish(c: &mut Calls<'_>, mut o: Words) -> Result<u64, String> {
    o[2] = o.address() + 32;
    // BytecodePattern::m_flatProgram at +0x58 is the owning mini RegExp.
    if o[7] & 255 == BYTE_CODE {
        o[9] = o.address() + 8;
        o[12] = o.address();
    }
    let bits = c.vm.alloc_native(NativeCell::Object(o))?.bits;
    if let Some(proto) = c.bindings.intrinsics.get(&PROTOTYPE) {
        c.vm.native_cells.prototypes.insert(bits, proto.bits);
    }
    let key = c.layout.intern(&c.image, "lastIndex")?;
    let cells = &mut c.vm.native_cells;
    cells
        .descriptors
        .entry(bits)
        .or_default()
        .insert(key, descriptors::WRITABLE);
    cells.added_keys.entry(bits).or_default().push(key);
    Ok(bits)
}

fn get(c: &mut Calls<'_>, object: u64, name: &str) -> Result<u64, String> {
    let key = c.layout.intern(&c.image, name)?;
    Ok(objects::get(c, object, key)?.unwrap_or(UNDEF))
}

fn is_regexp(c: &mut Calls<'_>, value: u64) -> Result<bool, String> {
    if !numbers::is_object(c, value) {
        return Ok(false);
    }
    let matcher = keyed::read(c, value, c.bindings.intrinsics[&js::SYMBOL_MATCH].bits)?;
    Ok(if matcher == UNDEF {
        exec::regexp(c, value).is_some()
    } else {
        c.truthy(matcher)
    })
}

fn require_global(c: &mut Calls<'_>, pattern: u64) -> Result<(), String> {
    if is_regexp(c, pattern)? {
        let flags = get(c, pattern, "flags")?;
        if matches!(flags, NULL | UNDEF) {
            return Err("Expected RegExp flags.".into());
        }
        let text = strings::text(c, flags)?;
        if !c.primitive_units(text)?.contains(&u16::from(b'g')) {
            return Err("Use a global regular expression with the g flag.".into());
        }
    }
    Ok(())
}

unsafe extern "sysv64" fn new(
    instance: InstancePtr,
    id: u32,
    flags: u32,
    _cache: u32,
) -> OperationResult {
    // SAFETY: the literal and flags refer to the current image's immutable record.
    let c = unsafe { calls(instance) };
    let value = literal(c, id, flags).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn shared(instance: InstancePtr, cache: u32, id: u32, flags: u32) -> u64 {
    // SAFETY: an empty shared cache may always materialize a fresh literal.
    unsafe { new(instance, id, flags, cache) }.value
}

unsafe extern "sysv64" fn copy(instance: InstancePtr, base: u64) -> OperationResult {
    // SAFETY: the stub keeps its shared literal live until this operation returns.
    let c = unsafe { calls(instance) };
    let value = match c.vm.native_cell(base) {
        Some(NativeCell::Object(o)) if o[0] == Header::regexp().bits() => {
            let mut clone = o.clone();
            clone[3] = enc_i32(0);
            publish(c, clone).unwrap_or_else(|e| c.fail(e))
        }
        _ => c.fail("Expected an AOT regular expression literal.".into()),
    };
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn text<const INDEX: usize>(
    instance: InstancePtr,
    base: u64,
) -> OperationResult {
    // SAFETY: the image holds the RegExpObject live while retrieving the cached string.
    let c = unsafe { calls(instance) };
    let name = if INDEX == 15 { "flags" } else { "source" };
    let value = get(c, base, name).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

const FULL_UNICODE: u32 = UNICODE | UNICODE_SETS;

fn compile(source: &[u16], flags: u32) -> Result<Regex, String> {
    if flags & FULL_UNICODE == FULL_UNICODE {
        return Err("A regular expression cannot use both u and v.".into());
    }
    let options = Flags {
        icase: flags & IGNORE_CASE != 0,
        multiline: flags & MULTILINE != 0,
        dot_all: flags & DOT_ALL != 0,
        unicode: flags & FULL_UNICODE != 0,
        unicode_sets: flags & UNICODE_SETS != 0,
        ..Flags::default()
    };
    let compiled = if options.unicode {
        let points = char::decode_utf16(source.iter().copied()).map(|ch| match ch {
            Ok(ch) => ch as u32,
            Err(e) => u32::from(e.unpaired_surrogate()),
        });
        Regex::from_unicode(points, options)
    } else {
        Regex::from_unicode(source.iter().copied().map(u32::from), options)
    };
    compiled.map_err(|e| format!("Invalid regular expression: {e}"))
}

fn search(regex: &Regex, flags: u32, input: &[u16], mut start: usize) -> Option<Match> {
    if start > input.len() {
        return None;
    }
    let found = if flags & FULL_UNICODE != 0 {
        if start > 0
            && matches!(input.get(start), Some(0xdc00..=0xdfff))
            && matches!(input.get(start - 1), Some(0xd800..=0xdbff))
        {
            start -= 1;
        }
        regex.find_from_utf16(input, start).next()?
    } else {
        regex.find_from_ucs2(input, start).next()?
    };
    (flags & STICKY == 0 || found.start() == start).then_some(found)
}

fn advance(input: &[u16], index: usize, flags: u32) -> usize {
    let pair = flags & FULL_UNICODE != 0
        && matches!(input.get(index), Some(0xd800..=0xdbff))
        && matches!(input.get(index + 1), Some(0xdc00..=0xdfff));
    index + 1 + usize::from(pair)
}
fn string(c: &mut Calls<'_>, units: &[u16]) -> Result<u64, String> {
    if units.len() > i32::MAX as usize {
        return Err("AOT regular expression output exceeds the string length limit.".into());
    }
    let text = FlatString::from_utf16(Header::string(), units.iter().copied());
    Ok(c.vm.alloc_native(NativeCell::String(text))?.bits)
}

#[cfg(test)]
fn find(
    source: &[u16],
    flags: u32,
    subject: &[u16],
    start: usize,
) -> Result<Option<usize>, String> {
    Ok(search(&compile(source, flags)?, flags, subject, start).map(|m| m.end()))
}

fn pattern_units(c: &mut Calls<'_>, pattern: u64) -> Result<Vec<u16>, String> {
    if pattern == UNDEF {
        return Ok(vec![]);
    }
    let pattern = strings::text(c, pattern)?;
    c.primitive_units(pattern)
}

fn dynamic(c: &mut Calls<'_>, pattern: u64, flags: u32) -> Result<u64, String> {
    let source = pattern_units(c, pattern)?;
    compile_dynamic(c, &source, flags)
}

fn compile_dynamic(c: &mut Calls<'_>, source: &[u16], flags: u32) -> Result<u64, String> {
    compile(source, flags)?;
    let count = capture_layout(source, flags, |_, _| {});
    create(c, source, flags, count as u64)
}

fn capture_layout(source: &[u16], flags: u32, mut named: impl FnMut(usize, &[u16])) -> usize {
    let mut count = 0;
    let mut class = 0usize;
    let mut escaped = false;
    for (i, &unit) in source.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match unit {
            92 => escaped = true,
            91 if class == 0 || flags & UNICODE_SETS != 0 => class += 1,
            93 => class = class.saturating_sub(1),
            40 if class == 0 && source.get(i + 1) != Some(&63) => count += 1,
            40 if class == 0
                && source.get(i + 2) == Some(&60)
                && !matches!(source.get(i + 3), Some(61 | 33)) =>
            {
                count += 1;
                let rest = &source[i + 3..];
                if let Some(end) = rest.iter().position(|&u| u == 62) {
                    named(count, &rest[..end]);
                }
            }
            _ => {}
        }
    }
    count
}

struct RegExp;
#[skathi_macros::aot_class(RegExp)]
impl RegExp {
    #[dispatch]
    fn invoke(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        method(c, id, receiver, args)
    }
    #[getter(
        source,
        flags,
        hasIndices,
        global,
        ignoreCase,
        multiline,
        dotAll,
        unicode,
        unicodeSets,
        sticky
    )]
    fn getter(c: &mut Calls<'_>, id: u32, receiver: u64, _: &[u64]) -> Result<u64, String> {
        let name = builtin::RegExp.method_name(id)?;
        if name == "flags" {
            if !numbers::is_object(c, receiver) {
                return Err("RegExp flags requires an object receiver.".into());
            }
            let mut out = Vec::new();
            for (name, flag) in FLAG_NAMES.into_iter().zip(FLAGS.bytes()) {
                let value = get(c, receiver, name)?;
                if c.truthy(value) {
                    out.push(u16::from(flag));
                }
            }
            return string(c, &out);
        }
        if receiver == c.bindings.intrinsics[&PROTOTYPE].bits {
            return if name == "source" {
                Ok(c.vm.alloc_native(NativeCell::string("(?:)"))?.bits)
            } else {
                Ok(UNDEF)
            };
        }
        let re = exec::regexp(c, receiver).ok_or("Expected a regular expression receiver.")?;
        if name == "source" {
            return Ok(re[16]);
        }
        let index = FLAG_NAMES
            .iter()
            .position(|&n| n == name)
            .ok_or("Unknown RegExp flag.")?;
        Ok(enc_bool(re[7] & (1u64 << (16 + index)) != 0))
    }

    #[call]
    fn call(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        create_from(c, args, true)
    }

    #[constructor]
    fn constructor(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        create_from(c, args, false)
    }
}

fn create_from(c: &mut Calls<'_>, args: &[u64], as_function: bool) -> Result<u64, String> {
    let pattern = args.first().copied().unwrap_or(UNDEF);
    let flags_value = args.get(1).copied().unwrap_or(UNDEF);
    let is_re = is_regexp(c, pattern)?;
    if as_function
        && is_re
        && flags_value == UNDEF
        && get(c, pattern, "constructor")? == c.bindings.intrinsics[&builtin::RegExp.id].bits
    {
        return Ok(pattern);
    }
    let (source, flags_value) = if let Some(o) = exec::regexp(c, pattern) {
        let source = c.primitive_units(o[14])?;
        if flags_value == UNDEF {
            let flags = (o[7] >> 16) as u32 & 255;
            return compile_dynamic(c, &source, flags);
        }
        (source, flags_value)
    } else if is_re {
        let source = get(c, pattern, "source")?;
        let source = c.vm.native_cells.root(source)?;
        let flags = if flags_value == UNDEF {
            get(c, pattern, "flags")?
        } else {
            flags_value
        };
        let flags = c.vm.native_cells.root(flags)?;
        (pattern_units(c, source.bits)?, flags.bits)
    } else {
        (pattern_units(c, pattern)?, flags_value)
    };
    let mut flags = 0;
    if flags_value != UNDEF {
        let text = strings::text(c, flags_value)?;
        for flag in c.primitive_units(text)? {
            let index = FLAGS
                .bytes()
                .position(|b| u16::from(b) == flag)
                .ok_or("Invalid regular expression flag.")?;
            if flags & (1 << index) != 0 {
                return Err("Duplicate regular expression flag.".into());
            }
            flags |= 1 << index;
        }
    }
    compile_dynamic(c, &source, flags)
}

unsafe extern "sysv64" fn create_dynamic(
    p: InstancePtr,
    pattern: u64,
    flags: u32,
) -> OperationResult {
    // SAFETY: the stub keeps the pattern string live during allocation.
    let c = unsafe { calls(p) };
    OperationResult {
        value: dynamic(c, pattern, flags).unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

unsafe extern "sysv64" fn test_object<const BOXED: bool>(
    p: InstancePtr,
    base: u64,
    input: u64,
) -> OperationResult {
    // SAFETY: both operands are rooted by the caller until the operation returns.
    let c = unsafe { calls(p) };
    let value = exec::run(c, base, input, exec::TEST).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value: if BOXED { value } else { value & 1 },
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    parts::install(slots);
    replace::install(slots);
    slots[op::STRING_SPLIT_REG_EXP] = split::operation as *const ();
    slots[op::REG_EXP_TEST] = test_object::<false> as *const ();
    slots[op::REG_EXP_TEST_BOXED] = test_object::<true> as *const ();
    slots[op::REG_EXP_TEST_OF_OBJECT] = test_object::<true> as *const ();
    exec::install(slots);
    slots[op::NEW_REG_EXP_LITERAL] = new as *const ();
    slots[op::SHARED_REG_EXP_LITERAL] = shared as *const ();
    slots[op::COPY_OF_SHARED_REG_EXP_LITERAL] = copy as *const ();
    slots[op::NEW_REG_EXP] = create_dynamic as *const ();
    slots[op::REG_EXP_FLAGS] = text::<15> as *const ();
    slots[op::REG_EXP_SOURCE] = text::<16> as *const ();
}

#[cfg(test)]
mod tests;

#[cfg(test)]
fn check(source: &str, expected: &str) {
    use crate::aot::{
        entry::{tests, Instance},
        Image,
    };

    let bytes = tests::compile_named("entry.cjs", source);
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: this test runs a synchronous image with a live owner.
    unsafe { m.evaluate(1) }.unwrap();
    let value = m.global("result").unwrap();
    assert_eq!(m.text(&value).unwrap(), expected);
}

#[cfg(test)]
mod literal_tests {
    use crate::aot::{
        entry::{tests::compile, Instance},
        Image,
    };

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn regexp_call_preserves_identity_only_with_the_matching_constructor() {
        super::check(
            r#"
            const re = /a/g;
            re.lastIndex = 3;
            const copy = new RegExp(re);
            const log = [RegExp(re) === re, RegExp(re, undefined).lastIndex, copy !== re,
                copy.lastIndex, RegExp(re, "i").flags];
            re.constructor = Object;
            log.push(RegExp(re) !== re);
            const fake = { [Symbol.match]: true, constructor: RegExp, source: "b", flags: "i" };
            log.push(RegExp(fake) === fake, new RegExp(fake).test("B"));
            re.constructor = RegExp;
            re[Symbol.match] = false;
            log.push(RegExp(re) !== re);
            globalThis.result = log.join("|");
            "#,
            "true|3|true|0|i|true|true|true|true",
        );
    }

    #[test]
    fn test_uses_js_whitespace_and_utf16_offsets() {
        let run = |source: &str, flags: u32, input: &str, start| {
            super::find(
                &source.encode_utf16().collect::<Vec<_>>(),
                flags,
                &input.encode_utf16().collect::<Vec<_>>(),
                start,
            )
        };
        assert_eq!(
            run(r"(^|;)\s*display\s*:", 0, ";\u{a0}display:", 0).unwrap(),
            Some(10)
        );
        assert_eq!(run(r"^\d+$", 0, "١", 0).unwrap(), None);
        assert_eq!(run(r"^.$", 0, "🦀", 0).unwrap(), None);
        assert_eq!(run(r"^.$", super::UNICODE, "🦀", 0).unwrap(), Some(2));
        assert_eq!(run(r"^.$", 0, "\r", 0).unwrap(), None);
        assert_eq!(run(r"[^]+", 0, "\nX", 0).unwrap(), Some(2));
        assert_eq!(run(r"[]", 0, "]", 0).unwrap(), None);
        assert_eq!(run("z", super::STICKY, "🦀z", 1).unwrap(), None);
        assert_eq!(run("z", super::STICKY, "🦀z", 2).unwrap(), Some(3));
        let name = r"^[A-Za-z:_\u0080-\uFFFF][^\t\n\f\r \/>\0]*$";
        assert_eq!(run(name, 0, "элемент", 0).unwrap(), Some(7));
        assert_eq!(run(name, 0, "a/b", 0).unwrap(), None);
        assert_eq!(run(r"(?=a)a", 0, "a", 0).unwrap(), Some(1));
        assert_eq!(run(r"(a)\1", 0, "aa", 0).unwrap(), Some(2));
        assert_eq!(
            run(r"(?<=я)а", super::IGNORE_CASE, "ЯА", 0).unwrap(),
            Some(2)
        );
        assert_eq!(
            run(r"^\p{Letter}+$", super::UNICODE, "Привет", 0).unwrap(),
            Some(6)
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn test_matches_literal_and_cached_regexps_and_updates_last_index() {
        let bytes = compile(
            r#"
            const prefix = /^(is|get)[A-Z]/;
            const state = /z/g;
            globalThis.hasPrefix = (key:string) => prefix.test(key);
            globalThis.literal = (key:string) => /^(is|get)[A-Z]/.test(key);
            globalThis.nextMatch = (text:string) => state.test(text);
            globalThis.offset = () => state.lastIndex;
            globalThis.dynamic = (text:string) => new RegExp("^a[0-9]+$", "i").test(text);
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this synchronous module only tests regexps on flat strings.
        unsafe {
            m.evaluate(1).unwrap();
            for name in ["hasPrefix", "literal"] {
                let f = m.global(name).unwrap();
                for (input, expected) in [
                    ("isActive", true),
                    ("getTitle", true),
                    ("reset", false),
                    ("is3", false),
                ] {
                    let value = m.string(input).unwrap();
                    assert_eq!(m.call(&f, &[value]).unwrap().as_bool(), Some(expected));
                    m.collect(true);
                }
            }
            let dynamic = m.global("dynamic").unwrap();
            let input = m.string("A89").unwrap();
            assert_eq!(m.call(&dynamic, &[input]).unwrap().as_bool(), Some(true));
            let next = m.global("nextMatch").unwrap();
            let offset = m.global("offset").unwrap();
            for (matched, index) in [(true, 3.), (true, 4.), (false, 0.)] {
                let input = m.string("🦀zz").unwrap();
                assert_eq!(m.call(&next, &[input]).unwrap().as_bool(), Some(matched));
                assert_eq!(m.call(&offset, &[]).unwrap().as_number(), Some(index));
            }
        }
    }
    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn literal_metadata_survives_gc() {
        let bytes = compile(r#"globalThis.testRegExp = /\u0434\u0435\u043D\u044C[0-9]+/ig;"#);
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this module only stores a regular expression literal.
        unsafe { m.evaluate(1) }.unwrap();
        m.collect(true);
        let value = m.global("testRegExp").unwrap();
        let Some(super::NativeCell::Object(o)) = m.vm.native_cell(value.bits) else {
            panic!()
        };
        for (index, expected) in [(14, r"\u0434\u0435\u043D\u044C[0-9]+"), (15, "gi")] {
            let Some(super::NativeCell::String(s)) = m.vm.native_cell(o[index]) else {
                panic!()
            };
            assert_eq!(s.to_string_lossy(), expected);
        }
    }
}
