use super::{
    calls, capture_layout, compile, exec, record, search, Calls, InstancePtr, Match,
    OperationResult, ENTRY_COUNT, GLOBAL, STICKY,
};
use crate::aot::abi::op;
use redjs::webapi::util::{enc_i32, TRUE};
use std::borrow::Cow;
use std::ops::Range;

const RETRY: i64 = -2;

fn packed(range: Option<Range<usize>>) -> u64 {
    range.map_or(u64::MAX, |r| (r.start as u64) | ((r.end as u64) << 32))
}

pub(super) fn write(output: &mut [u64], hit: &Match) {
    for (pair, group) in output.iter_mut().zip(hit.groups()) {
        *pair = packed(group);
    }
}

unsafe extern "sysv64" fn flat<const WIDE: bool>(
    program: u64,
    characters: *const u8,
    len: u32,
    output: *mut u32,
    p: InstancePtr,
) -> i64 {
    // SAFETY: the stub passes the instance last and retains the program and subject.
    let c = unsafe { calls(p) };
    let Some(o) = exec::regexp(c, program) else {
        return RETRY;
    };
    let flags = (o[7] >> 16) as u32 & 255;
    let count = o[8] as u32 as usize + 1;
    if output.is_null() || (len != 0 && characters.is_null()) || count > 16 {
        return RETRY;
    }
    let Ok(regex) = c
        .primitive_units(o[14])
        .and_then(|source| compile(&source, flags))
    else {
        return RETRY;
    };
    let input: Cow<'_, [u16]> = if len == 0 {
        Cow::Borrowed(&[])
    } else if WIDE {
        // SAFETY: the UTF-16 entry receives len aligned code units of a live flat string.
        Cow::Borrowed(unsafe { std::slice::from_raw_parts(characters.cast(), len as usize) })
    } else {
        // SAFETY: the Latin-1 entry receives len bytes of a live flat string.
        let bytes = unsafe { std::slice::from_raw_parts(characters, len as usize) };
        Cow::Owned(bytes.iter().copied().map(u16::from).collect())
    };
    let Some(hit) = search(&regex, flags, &input, 0) else {
        return -1;
    };
    if hit.captures.len() + 1 != count {
        return RETRY;
    }
    for (i, range) in hit.groups().enumerate() {
        // SAFETY: the caller reserves two u32 offsets per group including group zero.
        unsafe { output.cast::<u64>().add(i).write_unaligned(packed(range)) };
    }
    hit.start() as i64
}

unsafe extern "sysv64" fn in_parts(p: InstancePtr, re: u64, input: u64) -> OperationResult {
    // SAFETY: the stub retains both operands and the instance through this call.
    let c = unsafe { calls(p) };
    let v = exec::run(c, re, input, exec::PARTS);
    exec::answer(c, v)
}

fn copy_output(c: &mut Calls<'_>, count: usize) -> Result<u64, String> {
    let pairs = c
        .layout
        .regexp_output
        .get(..count)
        .ok_or("AOT regular expression output is too short for this match.")?;
    let mut record = Vec::new();
    record
        .try_reserve_exact(count + 1)
        .map_err(|_| "Cannot save the AOT regular expression match.")?;
    record.push(count as u64);
    record.extend_from_slice(pairs);
    let record = record.into_boxed_slice();
    let address = record.as_ptr() as u64;
    c.layout.regexp_copies.push(record);
    Ok(address)
}

unsafe extern "sysv64" fn copy(p: InstancePtr, count: u32) -> OperationResult {
    // SAFETY: the active frame owns the VM output and all its saved match records.
    let c = unsafe { calls(p) };
    let v = copy_output(c, count as usize);
    exec::answer(c, v)
}

fn range(pair: u64, len: usize) -> Result<Option<Range<usize>>, String> {
    let start = pair as u32;
    if start == u32::MAX {
        return Ok(None);
    }
    let end = (pair >> 32) as usize;
    if start as usize > end || end > len {
        return Err("Invalid AOT regular expression match bounds.".into());
    }
    Ok(Some(start as usize..end))
}

fn group_name(mut units: &[u16]) -> Option<String> {
    let mut name = Vec::new();
    while let Some((&ch, tail)) = units.split_first() {
        units = tail;
        if ch != 92 {
            name.push(ch);
            continue;
        }
        units = units.strip_prefix(&[117])?;
        if let Some(rest) = units.strip_prefix(&[123]) {
            let end = rest.iter().position(|&u| u == 125)?;
            let point = u32::from_str_radix(&String::from_utf16(&rest[..end]).ok()?, 16).ok()?;
            name.extend_from_slice(char::from_u32(point)?.encode_utf16(&mut [0; 2]));
            units = &rest[end + 1..];
        } else {
            let text = String::from_utf16(units.get(..4)?).ok()?;
            name.push(u16::from_str_radix(&text, 16).ok()?);
            units = &units[4..];
        }
    }
    String::from_utf16(&name).ok()
}

fn materialize(
    c: &mut Calls<'_>,
    re: u64,
    input: u64,
    id: u32,
    form: u32,
    from_frame: bool,
) -> Result<u64, String> {
    let (source, flags, metadata) = if re == 0 {
        record(c, id)?
    } else {
        let o = exec::regexp(c, re).ok_or("Expected a regular expression for the AOT match.")?;
        (c.primitive_units(o[14])?, (o[7] >> 16) as u32 & 255, o[8])
    };
    let s = c.primitive_units(input)?;
    let count = metadata as u32 as usize + 1;
    let pairs = c
        .layout
        .regexp_output
        .get(..count)
        .ok_or("Incomplete AOT regular expression match.")?;
    let first = range(pairs[0], s.len())?.ok_or("Missing AOT regular expression match.")?;
    if form == exec::MATCH && flags & GLOBAL != 0 {
        let regex = compile(&source, flags)?;
        return exec::collect_matches(c, re, &regex, flags, &s, first);
    }
    let value = match form {
        exec::TEST | exec::PARTS => TRUE,
        exec::SEARCH => enc_i32(first.start as i32),
        exec::EXEC | exec::MATCH => {
            let bounds = pairs
                .iter()
                .map(|&pair| range(pair, s.len()))
                .collect::<Result<Vec<_>, _>>()?;
            let mut names = Vec::<(String, usize)>::new();
            capture_layout(&source, flags, |i, raw| {
                if i >= count {
                    return;
                }
                if let Some(name) = group_name(raw) {
                    if let Some((_, index)) = names.iter_mut().find(|(key, _)| *key == name) {
                        if bounds[i].is_some() {
                            *index = i;
                        }
                    } else {
                        names.push((name, i));
                    }
                }
            });
            exec::result(c, input, first.start, flags, |c, indices| {
                let keys = names
                    .iter()
                    .map(|(key, index)| (key.as_str(), Some(*index)));
                exec::capture_values(c, &s, bounds.iter().cloned(), keys, indices)
            })?
        }
        _ => return Err("Unknown AOT regular expression match form.".into()),
    };
    if !from_frame && re != 0 && form != exec::SEARCH && flags & (GLOBAL | STICKY) != 0 {
        exec::set_index(c, re, first.end)?;
    }
    Ok(value)
}

unsafe extern "sysv64" fn literal(
    p: InstancePtr,
    re: u64,
    input: u64,
    id: u32,
    form: u32,
) -> OperationResult {
    // SAFETY: the stub has already matched and left its bounds in the VM output.
    let c = unsafe { calls(p) };
    let v = materialize(c, re, input, id, form, false);
    exec::answer(c, v)
}

unsafe extern "sysv64" fn match_array(
    p: InstancePtr,
    re: u64,
    input: u64,
    saved: *const u64,
) -> OperationResult {
    // SAFETY: the stub keeps the record and operands live until the array is built.
    let c = unsafe { calls(p) };
    let v = (|| {
        let o = exec::regexp(c, re).ok_or("Expected a regular expression for the AOT match.")?;
        let count = o[8] as u32 as usize + 1;
        // SAFETY: a frame record starts with its uint64_t count followed by that many pairs.
        if saved.is_null() || unsafe { saved.read_unaligned() } != count as u64 {
            return Err("Invalid AOT regular expression match record.".into());
        }
        let pairs = c.layout.regexp_output(count);
        // SAFETY: the checked record is in the caller's stack slot or a separate saved copy.
        unsafe {
            std::ptr::copy_nonoverlapping(
                saved.add(1).cast::<u8>(),
                pairs.as_mut_ptr().cast(),
                std::mem::size_of_val(pairs),
            );
        }
        materialize(c, re, input, 0, exec::EXEC, true)
    })();
    exec::answer(c, v)
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::REG_EXP_MATCH_FLAT_PROGRAM8] = flat::<false> as *const ();
    slots[op::REG_EXP_MATCH_FLAT_PROGRAM16] = flat::<true> as *const ();
    slots[op::REG_EXP_MATCH_LITERAL] = literal as *const ();
    slots[op::REG_EXP_MATCH_ARRAY] = match_array as *const ();
    slots[op::REG_EXP_MATCH_IN_PARTS] = in_parts as *const ();
    slots[op::COPY_REG_EXP_MATCH] = copy as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::{callbacks, tests::fixture};
    use redjs::webapi::util::FALSE;

    #[test]
    fn offsets_distinguish_empty_missing_and_out_of_bounds() {
        let regex = regress::Regex::new("()(x)?").unwrap();
        let hit = search(&regex, 0, &[], 0).unwrap();
        let mut pairs = [42; 3];
        write(&mut pairs, &hit);
        assert_eq!(pairs, [0, 0, u64::MAX]);
        assert_eq!(range(0, 0).unwrap(), Some(0..0));
        assert_eq!(range(u64::MAX, 0).unwrap(), None);
        assert!(range(2 | (1 << 32), 2).is_err());
        assert!(range(1 << 32, 0).is_err());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn finish_uses_the_supplied_match_and_advances_empty_unicode_matches() {
        fixture("(s:string) { return /(?:)/u.exec(s); }", |m, _| {
            let input = m.string("a🦀b").unwrap();
            // SAFETY: the instance stays pinned through this synchronous frame.
            unsafe { m.context() };
            callbacks::with_frame(&mut m.vm, |c| {
                let re = super::super::literal(c, 0, GLOBAL | super::super::UNICODE)?;
                exec::set_index(c, re, 3)?;
                c.layout.regexp_output[0] = packed(Some(1..1));
                let finish = |c: &mut Calls<'_>, object, form| {
                    // SAFETY: the stub operands and the first match are live throughout the call.
                    unsafe {
                        c.run_native(|p| literal(p.cast(), object, input.bits, 0, form).value)
                    }
                };
                assert_eq!(finish(c, 0, exec::SEARCH)?, enc_i32(1));
                assert_eq!(finish(c, re, exec::SEARCH)?, enc_i32(1));
                assert_eq!(exec::regexp(c, re).unwrap()[3], enc_i32(3));
                assert_eq!(finish(c, re, exec::PARTS)?, TRUE);
                assert_eq!(exec::regexp(c, re).unwrap()[3], enc_i32(1));
                let matches = finish(c, re, exec::MATCH)?;
                let Some(super::super::NativeCell::Array(items)) = c.vm.native_cell(matches) else {
                    panic!()
                };
                assert_eq!(items.len(), 3);
                assert_eq!(exec::regexp(c, re).unwrap()[3], enc_i32(0));
                Ok(())
            })
            .unwrap();
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn saved_parts_survive_another_match_and_keep_the_new_last_index() {
        fixture(
            r#"(m:RegExpExecArray) {
            return [m.index,m.input,m.length,m[0],m[2],m.groups!.word,
                m.indices!.groups!.word!.join(","),m.indices![2]===undefined].join("|");
        }"#,
            |m, inspect| {
                let text = m.string("🦀ababx").unwrap();
                let source = m
                    .string(r"(?<w\u006Frd>ab)(x)?()()()()()()()()()()()()()()()")
                    .unwrap();
                // SAFETY: the instance stays pinned through the synchronous native frame.
                unsafe { m.context() };
                let bits = callbacks::with_frame(&mut m.vm, |c| {
                    let re = super::super::dynamic(c, source.bits, GLOBAL | STICKY | 1)?;
                    exec::set_index(c, re, 2)?;
                    // SAFETY: all operands and output buffers are owned by this frame.
                    let bits = unsafe {
                        c.run_native(|p| {
                            let p = p.cast();
                            assert_eq!(in_parts(p, re, text.bits).value, TRUE);
                            let saved = copy(p, 18).value;
                            assert_eq!(in_parts(p, re, text.bits).value, TRUE);
                            match_array(p, re, text.bits, saved as *const u64).value
                        })
                    }?;
                    assert_eq!(exec::regexp(c, re).unwrap()[3], enc_i32(7));
                    assert_eq!(c.layout.regexp_output[0], 2 | (4 << 32));
                    assert_eq!(c.layout.regexp_output[2], u64::MAX);
                    // SAFETY: the same RegExp is still live at the end of the subject.
                    let miss =
                        unsafe { c.run_native(|p| in_parts(p.cast(), re, text.bits).value) }?;
                    assert_eq!(miss, FALSE);
                    assert_eq!(exec::regexp(c, re).unwrap()[3], enc_i32(0));
                    Ok(bits)
                })
                .unwrap();
                let hit = m.vm.native_cells.root(bits).unwrap();
                m.collect(true);
                // SAFETY: the probe only inspects the rooted saved match.
                let value = unsafe { m.call(inspect, &[hit]) }.unwrap();
                assert_eq!(m.text(&value).unwrap(), "2|🦀ababx|18|ab||ab|2,4|true");
            },
        );
    }
}
