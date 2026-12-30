use super::{arrays::access, numbers, objects, Calls, NativeCell, UNDEF};
use redjs::webapi::util::NULL;
use std::ffi::{c_char, c_void, CStr, CString};

#[cfg(any(windows, target_os = "linux"))]
macro_rules! icu_symbol {
    ($name:literal) => {
        concat!($name, "_", env!("SK_ICU_MAJOR"))
    };
}

#[cfg(target_os = "macos")]
macro_rules! icu_symbol {
    ($name:literal) => {
        $name
    };
}

mod calendar;
mod number;
pub(super) use number::number;
pub(super) mod pattern;
pub(super) mod strings;
pub(super) use calendar::{date, offset};

type Handle = *mut c_void;
struct Owned(Handle, unsafe extern "C" fn(Handle));

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner paired with the ICU factory's close function.
        unsafe { (self.1)(self.0) };
    }
}

fn check(status: i32) -> Result<(), String> {
    if status > 0 {
        Err(format!(
            "ICU error {status}. Check the locale and formatting options."
        ))
    } else {
        Ok(())
    }
}

fn owned(
    handle: Handle,
    status: i32,
    close: unsafe extern "C" fn(Handle),
) -> Result<Owned, String> {
    if handle.is_null() {
        return Err(format!(
            "Cannot open ICU formatter (error {status}). Check the locale and options."
        ));
    }
    let handle = Owned(handle, close);
    check(status)?;
    Ok(handle)
}

fn output(mut format: impl FnMut(*mut u16, i32, *mut i32) -> i32) -> Result<Vec<u16>, String> {
    const U_BUFFER_OVERFLOW_ERROR: i32 = 15;
    let mut buffer = vec![0u16; 128];
    let mut status = 0;
    let mut len = format(buffer.as_mut_ptr(), buffer.len() as i32, &mut status);
    if status == U_BUFFER_OVERFLOW_ERROR && len > 0 {
        buffer.resize(len as usize, 0);
        status = 0;
        len = format(buffer.as_mut_ptr(), len, &mut status);
    }
    check(status)?;
    if len as usize > buffer.len() {
        return Err("Invalid ICU output length.".into());
    }
    buffer.truncate(len as usize);
    Ok(buffer)
}

#[cfg_attr(target_os = "macos", link(name = "icucore"))]
unsafe extern "C" {
    #[link_name = icu_symbol!("uloc_forLanguageTag")]
    fn language_tag(
        tag: *const c_char,
        out: *mut c_char,
        size: i32,
        parsed: *mut i32,
        status: *mut i32,
    ) -> i32;
    #[link_name = icu_symbol!("uloc_getDefault")]
    fn default_locale() -> *const c_char;
    #[link_name = icu_symbol!("uloc_countAvailable")]
    fn locale_count() -> i32;
    #[link_name = icu_symbol!("uloc_getAvailable")]
    fn locale_id(index: i32) -> *const c_char;
    #[link_name = icu_symbol!("uloc_toLegacyType")]
    fn legacy_type(key: *const c_char, value: *const c_char) -> *const c_char;
    #[link_name = icu_symbol!("uloc_setKeywordValue")]
    fn set_keyword(
        key: *const c_char,
        value: *const c_char,
        locale: *mut c_char,
        capacity: i32,
        status: *mut i32,
    ) -> i32;
}

enum Selection {
    First,
    Supported,
}

fn supported(id: &CStr) -> bool {
    use std::{collections::HashSet, sync::OnceLock};
    static LANGUAGES: OnceLock<HashSet<Vec<u8>>> = OnceLock::new();
    fn language(id: &CStr) -> &[u8] {
        id.to_bytes()
            .split(|b| matches!(b, b'_' | b'@'))
            .next()
            .unwrap()
    }
    let languages = LANGUAGES.get_or_init(|| {
        // SAFETY: ICU owns the terminated locale names for every index below the count.
        unsafe {
            (0..locale_count())
                .map(|index| language(CStr::from_ptr(locale_id(index))).to_vec())
                .collect()
        }
    });
    languages.contains(language(id))
}

fn locale(c: &mut Calls<'_>, value: u64, selection: Selection) -> Result<CString, String> {
    if value == NULL {
        return Err("Locales cannot be null. Supply a locale tag or list of tags.".into());
    }
    if matches!(c.vm.native_cell(value), Some(NativeCell::String(_))) {
        return parse_tag(c, value);
    }
    let mut selected = None;
    if numbers::is_object(c, value) {
        for i in 0..access::length(c, value)? {
            let item = access::element(c, value, i, true)?;
            if item == 0 {
                continue;
            }
            let item = if numbers::is_object(c, item) {
                super::strings::text(c, item)?
            } else {
                item
            };
            let id = parse_tag(c, item)?;
            if selected.is_none() && (matches!(selection, Selection::First) || supported(&id)) {
                selected = Some(id);
            }
        }
    }
    // SAFETY: ICU owns this nul-terminated locale ID for the lifetime of the default locale.
    Ok(selected.unwrap_or_else(|| unsafe { CStr::from_ptr(default_locale()) }.to_owned()))
}

fn parse_tag(c: &Calls<'_>, value: u64) -> Result<CString, String> {
    let Some(NativeCell::String(text)) = c.vm.native_cell(value) else {
        return Err("Expected a locale tag or list of tags.".into());
    };
    let tag = CString::new(text.to_string_lossy()).map_err(|_| "Invalid locale tag.")?;
    let mut parts = tag.as_bytes().split(|&b| b == b'-');
    let language = parts.next().unwrap();
    // ICU also accepts extlangs and grandfathered BCP 47 tags, outside Unicode locale IDs.
    if !matches!(language.len(), 2 | 3 | 5..=8)
        || !language.iter().all(u8::is_ascii_alphabetic)
        || parts
            .take_while(|part| part.len() > 1)
            .any(|part| part.len() == 3 && !part.iter().all(u8::is_ascii_digit))
    {
        return Err("Invalid locale tag. Use a BCP 47 language tag.".into());
    }
    let mut out = [0u8; 512];
    let (mut parsed, mut status) = (0, 0);
    // SAFETY: tag is terminated and out has the declared capacity.
    let len = unsafe {
        language_tag(
            tag.as_ptr(),
            out.as_mut_ptr().cast(),
            out.len() as i32,
            &mut parsed,
            &mut status,
        )
    };
    if parsed == 0
        || parsed as usize != tag.as_bytes().len()
        || status > 0
        || len as usize > out.len()
    {
        return Err("Invalid locale tag. Use a BCP 47 language tag.".into());
    }
    CString::new(&out[..len as usize]).map_err(|_| "Invalid locale tag.".into())
}

fn option(c: &mut Calls<'_>, options: u64, name: &str) -> Result<u64, String> {
    if options == UNDEF {
        return Ok(UNDEF);
    }
    if options == NULL {
        return Err("Formatting options cannot be null.".into());
    }
    let key = c.layout.intern(&c.image, name)?;
    Ok(objects::get(c, options, key)?.unwrap_or(UNDEF))
}

fn text(c: &mut Calls<'_>, options: u64, name: &str) -> Result<Option<String>, String> {
    let value = option(c, options, name)?;
    if value == UNDEF {
        return Ok(None);
    }
    let value = super::strings::text(c, value)?;
    Ok(Some(String::from_utf16_lossy(&c.primitive_units(value)?)))
}

fn digits(
    c: &mut Calls<'_>,
    options: u64,
    name: &str,
    min: usize,
    max: usize,
) -> Result<Option<usize>, String> {
    let value = option(c, options, name)?;
    if value == UNDEF {
        return Ok(None);
    }
    let n = numbers::coerce(c, value)?;
    if !(min as f64..=max as f64).contains(&n) {
        return Err(format!("{name} must be between {min} and {max}."));
    }
    Ok(Some(n as usize))
}

fn validate_matcher(c: &mut Calls<'_>, options: u64) -> Result<(), String> {
    match text(c, options, "localeMatcher")?.as_deref() {
        None | Some("lookup" | "best fit") => Ok(()),
        _ => Err("Invalid localeMatcher. Use lookup or best fit.".into()),
    }
}

fn keyword(loc: CString, key: &CStr, value: &str) -> Result<CString, String> {
    if !value
        .split('-')
        .all(|s| (3..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err(format!("Invalid {} identifier.", key.to_string_lossy()));
    }
    let kind = CString::new(value).map_err(|_| "Invalid locale keyword.")?;
    if key == c"numbers" && !number::supports_system(&kind)? {
        return Ok(loc);
    }
    let mut out = loc.into_bytes_with_nul();
    out.resize(1024, 0);
    let mut status = 0;
    // SAFETY: the terminated keyword strings and mutable locale buffer outlive both ICU calls.
    let len = unsafe {
        let name = legacy_type(key.as_ptr(), kind.as_ptr());
        if name.is_null() {
            return Err("Invalid locale keyword.".into());
        }
        set_keyword(
            key.as_ptr(),
            name,
            out.as_mut_ptr().cast(),
            out.len() as i32,
            &mut status,
        )
    };
    check(status)?;
    out.truncate(len as usize);
    CString::new(out).map_err(|_| "Invalid locale.".into())
}

fn formatting_locale(
    c: &mut Calls<'_>,
    locales: u64,
    options: u64,
    date: bool,
) -> Result<CString, String> {
    let mut loc = locale(c, locales, Selection::Supported)?;
    validate_matcher(c, options)?;
    if date && let Some(calendar) = text(c, options, "calendar")? {
        loc = keyword(loc, c"calendar", &calendar)?;
    }
    if let Some(system) = text(c, options, "numberingSystem")? {
        loc = keyword(loc, c"numbers", &system)?;
    }
    Ok(loc)
}

#[cfg(test)]
mod tests {
    use crate::aot::{entry::tests::fixture, Value};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn locale_lists_validate_every_tag_even_after_a_match() {
        fixture(
            r#"(tag: string) { return (5).toLocaleString(["en",tag]); }"#,
            |m, f| {
                for tag in ["en_US", "abc-def", "en-GB-oed", "x-private", "abcd", "en-u"] {
                    let arg = m.string(tag).unwrap();
                    // SAFETY: this fixture validates only its rooted string argument.
                    let err = unsafe { m.call(f, &[arg]) }.unwrap_err();
                    assert!(err.contains("locale tag"), "{tag}: {err}");
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn validates_options_before_applying_the_requested_style() {
        fixture(
            r#"(date: boolean, key: string, value: string) {
            const opts = {[key]:value};
            return date ? new Date(0).toLocaleString("en",opts) : (5).toLocaleString("en",opts);
        }"#,
            |m, f| {
                for (date, key, value, message) in [
                    (true, "formatMatcher", "bad", "formatMatcher"),
                    (true, "timeZone", "Moon/Station", "timeZone"),
                    (false, "currency", "EU", "currency code"),
                    (false, "currencySign", "bad", "currencySign"),
                    (false, "currencyDisplay", "bad", "currencyDisplay"),
                    (false, "unit", "bad", "valid unit"),
                    (false, "unitDisplay", "bad", "unitDisplay"),
                    (false, "compactDisplay", "bad", "compactDisplay"),
                ] {
                    let args = [
                        Value::boolean(date),
                        m.string(key).unwrap(),
                        m.string(value).unwrap(),
                    ];
                    // SAFETY: this fixture supplies invalid data to built-in formatters only.
                    let err = unsafe { m.call(f, &args) }.unwrap_err();
                    assert!(err.contains(message), "{key}: {err}");
                }
            },
        );
    }
}
