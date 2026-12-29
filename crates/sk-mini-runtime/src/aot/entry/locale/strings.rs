use super::{check, locale, option, output, owned, text, Calls, Handle, Selection, UNDEF};
use crate::aot::abi::builtin;
use crate::aot::entry::{errors, strings};
use std::ffi::{c_char, CString};

unsafe extern "C" {
    #[link_name = concat!("u_strToUpper_", env!("SK_ICU_MAJOR"))]
    fn upper(
        dest: *mut u16,
        capacity: i32,
        src: *const u16,
        len: i32,
        locale: *const c_char,
        status: *mut i32,
    ) -> i32;
    #[link_name = concat!("u_strToLower_", env!("SK_ICU_MAJOR"))]
    fn lower(
        dest: *mut u16,
        capacity: i32,
        src: *const u16,
        len: i32,
        locale: *const c_char,
        status: *mut i32,
    ) -> i32;
    #[link_name = concat!("unorm2_getNFCInstance_", env!("SK_ICU_MAJOR"))]
    fn nfc(status: *mut i32) -> Handle;
    #[link_name = concat!("unorm2_getNFDInstance_", env!("SK_ICU_MAJOR"))]
    fn nfd(status: *mut i32) -> Handle;
    #[link_name = concat!("unorm2_getNFKCInstance_", env!("SK_ICU_MAJOR"))]
    fn nfkc(status: *mut i32) -> Handle;
    #[link_name = concat!("unorm2_getNFKDInstance_", env!("SK_ICU_MAJOR"))]
    fn nfkd(status: *mut i32) -> Handle;
    #[link_name = concat!("unorm2_normalize_", env!("SK_ICU_MAJOR"))]
    fn normalize_units(
        norm: Handle,
        src: *const u16,
        len: i32,
        dest: *mut u16,
        capacity: i32,
        status: *mut i32,
    ) -> i32;
    #[link_name = concat!("ucol_open_", env!("SK_ICU_MAJOR"))]
    fn open(locale: *const c_char, status: *mut i32) -> Handle;
    #[link_name = concat!("ucol_close_", env!("SK_ICU_MAJOR"))]
    fn close(collator: Handle);
    #[link_name = concat!("ucol_setAttribute_", env!("SK_ICU_MAJOR"))]
    fn set(collator: Handle, attr: i32, value: i32, status: *mut i32);
    #[link_name = concat!("ucol_strcoll_", env!("SK_ICU_MAJOR"))]
    fn collate(collator: Handle, left: *const u16, l: i32, right: *const u16, r: i32) -> i32;
}

pub(in crate::aot::entry) fn case(
    c: &mut Calls<'_>,
    base: u64,
    locales: u64,
    to_upper: bool,
) -> Result<u64, String> {
    let loc = locale(c, locales, Selection::First)?;
    let input = c.primitive_units(base)?;
    let map = if to_upper { upper } else { lower };
    // SAFETY: input and destination are disjoint buffers of the indicated lengths. loc is terminated.
    let units = output(|dest, len, status| unsafe {
        map(
            dest,
            len,
            input.as_ptr(),
            input.len() as i32,
            loc.as_ptr(),
            status,
        )
    })?;
    strings::emit(c, units)
}

pub(in crate::aot::entry) fn normalize(
    c: &mut Calls<'_>,
    base: u64,
    form: u64,
) -> Result<u64, String> {
    let get = if form == UNDEF {
        nfc
    } else {
        let form = strings::text(c, form)?;
        match String::from_utf16_lossy(&c.primitive_units(form)?).as_str() {
            "NFC" => nfc,
            "NFD" => nfd,
            "NFKC" => nfkc,
            "NFKD" => nfkd,
            _ => return Err("Use NFC, NFD, NFKC or NFKD for string normalization.".into()),
        }
    };
    let mut status = 0;
    let input = c.primitive_units(base)?;
    // SAFETY: ICU owns this immutable singleton. The source and writable output never overlap.
    let units = unsafe {
        let norm = get(&mut status);
        check(status)?;
        output(|dest, len, status| {
            normalize_units(norm, input.as_ptr(), input.len() as i32, dest, len, status)
        })?
    };
    strings::emit(c, units)
}

fn collation_locale(c: &mut Calls<'_>, locales: u64, options: u64) -> Result<CString, String> {
    let loc = locale(c, locales, Selection::Supported)?;
    let search = match text(c, options, "usage")?.as_deref() {
        None | Some("sort") => false,
        Some("search") => true,
        _ => return Err("Comparison usage must be sort or search.".into()),
    };
    super::validate_matcher(c, options)?;
    let loc = match text(c, options, "collation")?.as_deref() {
        None | Some("search" | "standard") => loc,
        Some(kind) => super::keyword(loc, c"collation", kind).inspect_err(|message| {
            errors::raise(c, builtin::RangeError.id, message);
        })?,
    };
    if search {
        super::keyword(loc, c"collation", "search")
    } else {
        Ok(loc)
    }
}

pub(in crate::aot::entry) fn compare(
    c: &mut Calls<'_>,
    base: u64,
    other: u64,
    locales: u64,
    options: u64,
) -> Result<i32, String> {
    const PRIMARY: i32 = 0;
    const SECONDARY: i32 = 1;
    const TERTIARY: i32 = 2;
    const OFF: i32 = 16;
    const ON: i32 = 17;
    const SHIFTED: i32 = 20;
    const NON_IGNORABLE: i32 = 21;
    const LOWER_FIRST: i32 = 24;
    const UPPER_FIRST: i32 = 25;
    const ALTERNATE_HANDLING: i32 = 1;
    const CASE_FIRST: i32 = 2;
    const CASE_LEVEL: i32 = 3;
    const NORMALIZATION: i32 = 4;
    const STRENGTH: i32 = 5;
    const NUMERIC: i32 = 7;
    let loc = collation_locale(c, locales, options)?;
    let numeric = option(c, options, "numeric")?;
    let case_first = match text(c, options, "caseFirst")?.as_deref() {
        None => None,
        Some("false") => Some(OFF),
        Some("lower") => Some(LOWER_FIRST),
        Some("upper") => Some(UPPER_FIRST),
        _ => return Err("caseFirst must be upper, lower or false.".into()),
    };
    let sensitivity = match text(c, options, "sensitivity")?.as_deref() {
        None => None,
        Some("base") => Some((PRIMARY, OFF)),
        Some("accent") => Some((SECONDARY, OFF)),
        Some("case") => Some((PRIMARY, ON)),
        Some("variant") => Some((TERTIARY, OFF)),
        _ => return Err("Unknown comparison sensitivity.".into()),
    };
    let punctuation = option(c, options, "ignorePunctuation")?;
    let a = c.primitive_units(base)?;
    let b = c.primitive_units(other)?;
    let mut status = 0;
    // SAFETY: the owned collator stays live while setting attributes and reading the two UTF-16 slices.
    unsafe {
        let collator = owned(open(loc.as_ptr(), &mut status), status, close)?;
        let mut attr = |key, value| set(collator.0, key, value, &mut status);
        attr(NORMALIZATION, ON);
        if numeric != UNDEF {
            attr(NUMERIC, if c.truthy(numeric) { ON } else { OFF });
        }
        if let Some(value) = case_first {
            attr(CASE_FIRST, value);
        }
        if let Some((strength, level)) = sensitivity {
            attr(STRENGTH, strength);
            attr(CASE_LEVEL, level);
        }
        if punctuation != UNDEF {
            attr(
                ALTERNATE_HANDLING,
                if c.truthy(punctuation) {
                    SHIFTED
                } else {
                    NON_IGNORABLE
                },
            );
        }
        check(status)?;
        Ok(collate(
            collator.0,
            a.as_ptr(),
            a.len() as i32,
            b.as_ptr(),
            b.len() as i32,
        ))
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn search_validates_collation_before_reading_numeric() {
    crate::aot::entry::tests::fixture(
        r#"(collation: string) {
            let reads = 0;
            try {
                const opts = {usage:"search", collation, get numeric(){reads++;return false;}};
                "a".localeCompare("b", "en", opts as Intl.CollatorOptions);
                return 1 + reads;
            } catch (e) { return e instanceof RangeError && !reads ? 0 : -1; }
        }"#,
        |m, f| {
            for (kind, expected) in [("bad!", 0.), ("search", 2.), ("phonebk", 2.)] {
                let arg = m.string(kind).unwrap();
                // SAFETY: the rooted string is the only argument to the synchronous fixture.
                let value = unsafe { m.call(f, &[arg]) }.unwrap();
                assert_eq!(value.as_number(), Some(expected));
            }
        },
    );
}
