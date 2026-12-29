use super::{check, digits, formatting_locale, option, output, owned, text, Calls, Handle, UNDEF};
use crate::aot::abi::js;
use std::ffi::{c_char, CStr};
use std::ptr::{null, null_mut};

const UCAL_GREGORIAN: i32 = 1;
const UCAL_ZONE_OFFSET: i32 = 15;
const UCAL_DST_OFFSET: i32 = 16;
const UCAL_TZ_LOCAL_FORMER: i32 = 4;
const UDATPG_MATCH_HOUR_FIELD_LENGTH: i32 = 1 << 11;

#[derive(Clone, Copy, PartialEq)]
#[repr(i32)]
enum Style {
    Pattern = -2,
    None = -1,
    Full = 0,
    Long = 1,
    Medium = 2,
    Short = 3,
}

unsafe extern "C" {
    #[link_name = concat!("ucal_open_", env!("SK_ICU_MAJOR"))]
    fn calendar_open(
        zone: *const u16,
        len: i32,
        locale: *const c_char,
        kind: i32,
        status: *mut i32,
    ) -> Handle;
    #[link_name = concat!("ucal_close_", env!("SK_ICU_MAJOR"))]
    fn calendar_close(cal: Handle);
    #[link_name = concat!("ucal_setMillis_", env!("SK_ICU_MAJOR"))]
    fn set_millis(cal: Handle, ms: f64, status: *mut i32);
    #[link_name = concat!("ucal_get_", env!("SK_ICU_MAJOR"))]
    fn field(cal: Handle, index: i32, status: *mut i32) -> i32;
    #[link_name = concat!("ucal_getTimeZoneOffsetFromLocal_", env!("SK_ICU_MAJOR"))]
    fn local_offset(
        cal: Handle,
        gap: i32,
        overlap: i32,
        raw: *mut i32,
        dst: *mut i32,
        status: *mut i32,
    );
    #[link_name = concat!("ucal_openTimeZones_", env!("SK_ICU_MAJOR"))]
    fn zones_open(status: *mut i32) -> Handle;
    #[link_name = concat!("uenum_next_", env!("SK_ICU_MAJOR"))]
    fn zones_next(zones: Handle, len: *mut i32, status: *mut i32) -> *const c_char;
    #[link_name = concat!("uenum_close_", env!("SK_ICU_MAJOR"))]
    fn zones_close(zones: Handle);
    #[link_name = concat!("ucal_clone_", env!("SK_ICU_MAJOR"))]
    fn calendar_clone(calendar: Handle, status: *mut i32) -> Handle;
    #[link_name = concat!("ucal_getType_", env!("SK_ICU_MAJOR"))]
    fn calendar_type(calendar: Handle, status: *mut i32) -> *const c_char;
    #[link_name = concat!("ucal_setGregorianChange_", env!("SK_ICU_MAJOR"))]
    fn gregorian_change(calendar: Handle, ms: f64, status: *mut i32);
    #[link_name = concat!("udatpg_open_", env!("SK_ICU_MAJOR"))]
    fn patterns_open(locale: *const c_char, status: *mut i32) -> Handle;
    #[link_name = concat!("udatpg_close_", env!("SK_ICU_MAJOR"))]
    fn patterns_close(patterns: Handle);
    #[link_name = concat!("udatpg_getBestPatternWithOptions_", env!("SK_ICU_MAJOR"))]
    fn best(
        patterns: Handle,
        spec: *const u16,
        len: i32,
        options: i32,
        out: *mut u16,
        size: i32,
        status: *mut i32,
    ) -> i32;
    #[link_name = concat!("udat_open_", env!("SK_ICU_MAJOR"))]
    fn format_open(
        time: Style,
        date: Style,
        locale: *const c_char,
        zone: *const u16,
        len: i32,
        pattern: *const u16,
        plen: i32,
        status: *mut i32,
    ) -> Handle;
    #[link_name = concat!("udat_close_", env!("SK_ICU_MAJOR"))]
    fn format_close(fmt: Handle);
    #[link_name = concat!("udat_getCalendar_", env!("SK_ICU_MAJOR"))]
    fn get_calendar(fmt: Handle) -> Handle;
    #[link_name = concat!("udat_setCalendar_", env!("SK_ICU_MAJOR"))]
    fn set_calendar(fmt: Handle, calendar: Handle);
    #[link_name = concat!("udat_format_", env!("SK_ICU_MAJOR"))]
    fn format(
        fmt: Handle,
        ms: f64,
        out: *mut u16,
        size: i32,
        position: Handle,
        status: *mut i32,
    ) -> i32;
}

fn buffer_ptr(value: &[u16]) -> *const u16 {
    if value.is_empty() {
        null()
    } else {
        value.as_ptr()
    }
}

fn time_zone(id: &str) -> Result<Vec<u16>, String> {
    const INVALID: &str = "Invalid timeZone. Use an IANA zone name or an offset such as +05:30.";
    if id.starts_with(['+', '-']) {
        let digits = |s: &str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit());
        let (hour, tail) = id[1..].split_at_checked(2).ok_or(INVALID)?;
        let minute = if tail.is_empty() {
            "00"
        } else {
            tail.strip_prefix(':').unwrap_or(tail)
        };
        if !digits(hour) || hour > "23" || !digits(minute) || minute > "59" {
            return Err(INVALID.into());
        }
        return Ok(format!("GMT{}{hour}:{minute}", &id[..1])
            .encode_utf16()
            .collect());
    }

    static ZONES: std::sync::OnceLock<Result<Vec<String>, String>> = std::sync::OnceLock::new();
    let names = ZONES
        .get_or_init(|| {
            let mut status = 0;
            let mut names = Vec::new();
            // SAFETY: ICU owns each terminated zone ID until we advance or close the enumeration.
            unsafe {
                let zones = owned(zones_open(&mut status), status, zones_close)?;
                loop {
                    let id = zones_next(zones.0, null_mut(), &mut status);
                    check(status)?;
                    if id.is_null() {
                        return Ok(names);
                    }
                    let name = CStr::from_ptr(id).to_string_lossy();
                    if name != "Etc/Unknown" {
                        names.push(name.into_owned());
                    }
                }
            }
        })
        .as_ref()
        .map_err(Clone::clone)?;
    let name = names
        .iter()
        .find(|zone| zone.eq_ignore_ascii_case(id))
        .ok_or(INVALID)?;
    Ok(name.encode_utf16().collect())
}

fn zone_offset(zone: &[u16], ms: f64, local: bool) -> Result<i32, String> {
    let mut status = 0;
    // SAFETY: ICU copies the zone ID. The calendar is owned for the duration of the lookup.
    unsafe {
        let cal = owned(
            calendar_open(
                buffer_ptr(zone),
                zone.len() as i32,
                c"root".as_ptr(),
                UCAL_GREGORIAN,
                &mut status,
            ),
            status,
            calendar_close,
        )?;
        set_millis(cal.0, ms, &mut status);
        let (mut raw, mut dst) = (0, 0);
        if local {
            // ECMA-262 selects the offset before either kind of transition.
            local_offset(
                cal.0,
                UCAL_TZ_LOCAL_FORMER,
                UCAL_TZ_LOCAL_FORMER,
                &mut raw,
                &mut dst,
                &mut status,
            );
        } else {
            raw = field(cal.0, UCAL_ZONE_OFFSET, &mut status);
            dst = field(cal.0, UCAL_DST_OFFSET, &mut status);
        }
        check(status)?;
        Ok(raw + dst)
    }
}

pub(in super::super) fn offset(ms: f64, local: bool) -> Result<i32, String> {
    zone_offset(&[], ms, local)
}

fn style(s: Option<String>) -> Result<Style, String> {
    match s.as_deref() {
        None => Ok(Style::None),
        Some("full") => Ok(Style::Full),
        Some("long") => Ok(Style::Long),
        Some("medium") => Ok(Style::Medium),
        Some("short") => Ok(Style::Short),
        _ => Err("Unknown date or time style.".into()),
    }
}

fn skeleton(c: &mut Calls<'_>, opts: u64, id: u32, styled: bool) -> Result<String, String> {
    let hour = 'j';
    let mut spec = String::new();
    for (name, ch) in [
        ("weekday", 'E'),
        ("era", 'G'),
        ("year", 'y'),
        ("month", 'M'),
        ("day", 'd'),
        ("dayPeriod", 'B'),
        ("hour", hour),
        ("minute", 'm'),
        ("second", 's'),
    ] {
        let Some(value) = text(c, opts, name)? else {
            continue;
        };
        let alpha = matches!(ch, 'E' | 'G' | 'B');
        let width = match value.as_str() {
            "numeric" if !alpha => 1,
            "2-digit" if !alpha => 2,
            "short" if alpha || ch == 'M' => 3,
            "long" if alpha || ch == 'M' => 4,
            "narrow" if alpha || ch == 'M' => 5,
            _ => return Err(format!("Invalid format for {name}.")),
        };
        spec.extend(std::iter::repeat_n(ch, width));
    }
    if let Some(n) = digits(c, opts, "fractionalSecondDigits", 1, 3)? {
        spec.push_str(&"S".repeat(n));
    }
    let zone = match text(c, opts, "timeZoneName")?.as_deref() {
        None => "",
        Some("short") => "z",
        Some("long") => "zzzz",
        Some("shortOffset") => "O",
        Some("longOffset") => "OOOO",
        Some("shortGeneric") => "v",
        Some("longGeneric") => "vvvv",
        _ => return Err("Invalid timeZoneName.".into()),
    };
    if styled && (!spec.is_empty() || !zone.is_empty()) {
        return Err("Do not combine dateStyle or timeStyle with individual date fields.".into());
    }
    let use_defaults = match id {
        js::DATE_PROTO_TO_LOCALE_DATE_STRING => !spec.contains(['y', 'M', 'd', 'E']),
        js::DATE_PROTO_TO_LOCALE_TIME_STRING => !spec.contains([hour, 'm', 's', 'B', 'S']),
        _ => !spec.contains(['y', 'M', 'd', 'E', hour, 'm', 's', 'B', 'S']),
    };
    if !styled && use_defaults {
        if id != js::DATE_PROTO_TO_LOCALE_TIME_STRING {
            spec.push_str("yMd");
        }
        if !matches!(
            id,
            js::DATE_PROTO_TO_LOCALE_DATE_STRING | js::INTL_DATE_TIME_FORMAT
        ) {
            spec.push(hour);
            spec.push_str("ms");
        }
    }
    spec.push_str(zone);
    Ok(spec)
}

pub(in super::super) fn date(
    c: &mut Calls<'_>,
    ms: f64,
    id: u32,
    args: &[u64],
) -> Result<String, String> {
    let formatter = prepare(c, id, args, ms < 0.)?;
    render(&formatter, ms)
}

fn pattern(locale: &CStr, spec: &[u16]) -> Result<Vec<u16>, String> {
    let mut status = 0;
    // SAFETY: locale is terminated and the owned generator outlives both output calls.
    unsafe {
        let generator = owned(
            patterns_open(locale.as_ptr(), &mut status),
            status,
            patterns_close,
        )?;
        output(|out, size, status| {
            best(
                generator.0,
                spec.as_ptr(),
                spec.len() as i32,
                UDATPG_MATCH_HOUR_FIELD_LENGTH,
                out,
                size,
                status,
            )
        })
    }
}

fn preferred_cycle(locale: &CStr, hour12: bool) -> Result<&'static str, String> {
    // hour12 ignores the hc extension. ICU selects the locale's preferred pair via h/H.
    let mut base = locale.to_bytes_with_nul().to_vec();
    let mut status = 0;
    // SAFETY: removing a keyword keeps this ICU locale terminated within the original buffer.
    unsafe {
        super::set_keyword(
            c"hours".as_ptr(),
            null(),
            base.as_mut_ptr().cast(),
            base.len() as i32,
            &mut status,
        );
    }
    check(status)?;
    let base = CStr::from_bytes_until_nul(&base).map_err(|_| "Invalid locale.")?;
    let (spec, alternate, normal, other) = if hour12 {
        (b'h', b'K', "h12", "h11")
    } else {
        (b'H', b'k', "h23", "h24")
    };
    let best = pattern(base, &[u16::from(spec)])?;
    let mut fields = best.split(|&ch| ch == u16::from(b'\'')).step_by(2);
    Ok(if fields.any(|part| part.contains(&u16::from(alternate))) {
        other
    } else {
        normal
    })
}

pub(super) fn prepare(
    c: &mut Calls<'_>,
    id: u32,
    args: &[u64],
    proleptic: bool,
) -> Result<super::Owned, String> {
    let opts = args.get(1).copied().unwrap_or(UNDEF);
    let mut loc = formatting_locale(c, args.first().copied().unwrap_or(UNDEF), opts, true)?;
    let hour12 = option(c, opts, "hour12")?;
    let cycle = text(c, opts, "hourCycle")?;
    if let Some(value) = cycle.as_deref()
        && !matches!(value, "h11" | "h12" | "h23" | "h24")
    {
        return Err("Use h11, h12, h23 or h24 for hourCycle.".into());
    }
    if hour12 != UNDEF {
        let preferred = preferred_cycle(&loc, c.truthy(hour12))?;
        loc = super::keyword(loc, c"hours", preferred)?;
    } else if let Some(cycle) = cycle {
        loc = super::keyword(loc, c"hours", &cycle)?;
    }
    let zone = text(c, opts, "timeZone")?
        .as_deref()
        .map(time_zone)
        .transpose()?
        .unwrap_or_default();
    if let Some(matcher) = text(c, opts, "formatMatcher")?
        && !matches!(matcher.as_str(), "basic" | "best fit")
    {
        return Err("Invalid formatMatcher. Use basic or best fit.".into());
    }
    let mut date = style(text(c, opts, "dateStyle")?)?;
    let mut time = style(text(c, opts, "timeStyle")?)?;
    if (date != Style::None && id == js::DATE_PROTO_TO_LOCALE_TIME_STRING)
        || (time != Style::None && id == js::DATE_PROTO_TO_LOCALE_DATE_STRING)
    {
        return Err("The requested style is incompatible with this date method.".into());
    }
    let spec = skeleton(c, opts, id, date != Style::None || time != Style::None)?
        .encode_utf16()
        .collect::<Vec<_>>();
    let mut status = 0;
    // SAFETY: formatter and pattern generator own their internal buffers. All input slices
    // and the terminated locale remain live until formatting completes.
    unsafe {
        let pattern = if spec.is_empty() {
            vec![]
        } else {
            date = Style::Pattern;
            time = Style::Pattern;
            pattern(&loc, &spec)?
        };
        let fmt = owned(
            format_open(
                time,
                date,
                loc.as_ptr(),
                buffer_ptr(&zone),
                zone.len() as i32,
                buffer_ptr(&pattern),
                pattern.len() as i32,
                &mut status,
            ),
            status,
            format_close,
        )?;
        if proleptic {
            // JS extends the Gregorian calendar backwards. ICU normally switches to Julian in 1582.
            let calendar = get_calendar(fmt.0);
            let kind = calendar_type(calendar, &mut status);
            check(status)?;
            if !kind.is_null() && CStr::from_ptr(kind) == c"gregorian" {
                let copy = owned(
                    calendar_clone(calendar, &mut status),
                    status,
                    calendar_close,
                )?;
                gregorian_change(copy.0, f64::MIN, &mut status);
                check(status)?;
                set_calendar(fmt.0, copy.0);
            }
        }
        Ok(fmt)
    }
}

pub(super) fn render(fmt: &super::Owned, ms: f64) -> Result<String, String> {
    // SAFETY: the date formatter stays live and ICU writes at most size code units.
    let units =
        output(|out, size, status| unsafe { format(fmt.0, ms, out, size, null_mut(), status) })?;
    Ok(String::from_utf16_lossy(&units))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::tests::fixture;

    #[test]
    fn time_zone_names_ignore_case_and_offsets_are_minute_aligned() {
        redjs::icu::initialize().unwrap();
        for (zone, minutes) in [
            ("aSIa/kATHManDU", 330),
            ("utc", 0),
            ("+05:45", 345),
            ("-0330", -210),
            ("+23", 1380),
        ] {
            assert_eq!(
                zone_offset(&time_zone(zone).unwrap(), 0., false).unwrap(),
                minutes * 60_000,
                "{zone}"
            );
        }
        for zone in [
            "Etc/Unknown",
            "Not/AZone",
            "GMT+05:00",
            "-0:30",
            "+05:00:30",
            "+24",
            "+00:60",
            "",
        ] {
            assert!(time_zone(zone).is_err(), "{zone}");
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn gregorian_dates_before_1582_and_fixed_offsets() {
        fixture(
            r#"() {
            return new Date("1500-03-01T00:00:00Z").toLocaleDateString("en-US",{day:"2-digit",timeZone:"UTC"})
                 + "|" + new Date(0).toLocaleTimeString("en-US",{hour12:false, hour:"2-digit",minute:"2-digit",timeZone:"+05:45"});
        }"#,
            |m, f| {
                // SAFETY: this fixture takes no arguments and returns formatted text.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "01|05:45");
            },
        );
    }
    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn hour_cycle_overrides_and_calendar() {
        fixture(
            r#"() {
            const d = new Date(0);
            return [
                d.toLocaleTimeString("en-US",{timeZone:"UTC",hour:"2-digit",minute:"2-digit",hourCycle:"h24"}),
                d.toLocaleTimeString("en-US",{timeZone:"UTC",hour:"2-digit",minute:"2-digit",hourCycle:"h24",hour12:false}),
                d.toLocaleTimeString("en-US",{timeZone:"UTC",hour:"2-digit",minute:"2-digit",hourCycle:"h11"}),
                d.toLocaleDateString("en-US-u-ca-buddhist",{timeZone:"UTC",year:"numeric",calendar:"gregory"}),
            ].join("|");
        }"#,
            |m, f| {
                // SAFETY: the compiled fixture is closed over its own date and options.
                let value = unsafe { m.call(f, &[]) }.unwrap();
                let result = m.text(&value).unwrap();
                assert!(
                    result.starts_with("24:00|00:00|00:00") && result.ends_with("|1970"),
                    "{result}"
                );
            },
        );
    }

    #[test]
    fn new_york_gap_and_overlap_use_the_earlier_offset() {
        redjs::icu::initialize().unwrap();
        let ny = "America/New_York".encode_utf16().collect::<Vec<_>>();
        let hour = 3_600_000;
        for (wall, expected) in [(1710037800000., -5), (1730597400000., -4)] {
            assert_eq!(zone_offset(&ny, wall, true).unwrap(), expected * hour);
        }
        assert_eq!(zone_offset(&ny, 1710053999999., false).unwrap(), -5 * hour);
        assert_eq!(zone_offset(&ny, 1710054000000., false).unwrap(), -4 * hour);
    }
}
