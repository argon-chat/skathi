mod calendar;

use super::{
    boxed, locale, numbers, objects, Calls, Header, NativeCell, RuntimeTable, ENTRY_COUNT,
};
use crate::aot::abi::{class, js, op, ty};
use crate::aot::cell::Words;
use calendar::{clip, display, make, parse, parts, universal};
use redjs::webapi::util::{dec_f64, enc_f64, enc_i32, NULL, UNDEF};
use std::ops::RangeInclusive;
use std::time::{SystemTime, UNIX_EPOCH};

const PROTOTYPE: u32 = js::DATE_PROTOTYPE;
const MS_PER_DAY: i64 = 86_400_000;

const YEAR: usize = 0;
const MONTH: usize = 1;
const DAY: usize = 2;
const HOUR: usize = 3;
const MINUTE: usize = 4;
const SECOND: usize = 5;
const MILLISECOND: usize = 6;

fn now_ms() -> f64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(time) => time.as_millis() as f64,
        Err(time) => -(time.duration().as_millis() as f64),
    }
}

pub(super) fn time(c: &Calls<'_>, value: u64) -> Result<f64, String> {
    match c.vm.native_cell(value) {
        Some(NativeCell::Object(o)) if o.len() == 5 && Header::kind(o[0]) == ty::JS_DATE => {
            Ok(f64::from_bits(o[2]))
        }
        _ => Err("Date method requires a Date receiver.".into()),
    }
}

fn components(
    c: &mut Calls<'_>,
    args: &[u64],
    mut fields: [i64; 7],
    range: RangeInclusive<usize>,
    legacy_year: bool,
) -> Result<f64, String> {
    let mut valid = true;
    for (i, field) in fields[range].iter_mut().take(args.len().max(1)).enumerate() {
        let n = numbers::coerce(c, args.get(i).copied().unwrap_or(UNDEF))?;
        valid &= n.is_finite();
        *field = n as i64;
    }
    if legacy_year && (0..100).contains(&fields[YEAR]) {
        fields[YEAR] += 1900;
    }
    Ok(if valid { make(fields) } else { f64::NAN })
}

fn from_components(c: &mut Calls<'_>, args: &[u64]) -> Result<f64, String> {
    components(c, args, [0, 0, 1, 0, 0, 0, 0], YEAR..=MILLISECOND, true)
}

fn create_time(c: &mut Calls<'_>, args: &[u64]) -> Result<f64, String> {
    match args {
        [] => Ok(now_ms()),
        [value] => {
            if let Ok(ms) = time(c, *value) {
                return Ok(ms);
            }
            let value = numbers::primitive(c, *value, "default")?;
            if let Some(NativeCell::String(s)) = c.vm.native_cell(value) {
                parse(&s.to_string_lossy())
            } else {
                Ok(clip(numbers::number(c, value)?))
            }
        }
        _ => universal(from_components(c, args)?),
    }
}

fn string(c: &mut Calls<'_>, s: &str) -> Result<u64, String> {
    Ok(c.vm.alloc_native(NativeCell::string(s))?.bits)
}

fn set(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
    args: &[u64],
    local: bool,
) -> Result<u64, String> {
    let ms = time(c, receiver)?;
    let result = if id == js::DATE_PROTO_SET_TIME {
        clip(numbers::coerce(c, args.first().copied().unwrap_or(UNDEF))?)
    } else {
        let old = if ms.is_nan() {
            0
        } else if local {
            ms as i64 + i64::from(locale::offset(ms, false)?)
        } else {
            ms as i64
        };
        let range = match id {
            js::DATE_PROTO_SET_DATE | js::DATE_PROTO_SET_UTC_DATE => DAY..=DAY,
            js::DATE_PROTO_SET_FULL_YEAR | js::DATE_PROTO_SET_UTC_FULL_YEAR => YEAR..=DAY,
            js::DATE_PROTO_SET_HOURS | js::DATE_PROTO_SET_UTC_HOURS => HOUR..=MILLISECOND,
            js::DATE_PROTO_SET_MILLISECONDS | js::DATE_PROTO_SET_UTC_MILLISECONDS => {
                MILLISECOND..=MILLISECOND
            }
            js::DATE_PROTO_SET_MINUTES | js::DATE_PROTO_SET_UTC_MINUTES => MINUTE..=MILLISECOND,
            js::DATE_PROTO_SET_MONTH | js::DATE_PROTO_SET_UTC_MONTH => MONTH..=DAY,
            js::DATE_PROTO_SET_SECONDS | js::DATE_PROTO_SET_UTC_SECONDS => SECOND..=MILLISECOND,
            js::DATE_PROTO_SET_YEAR => YEAR..=YEAR,
            _ => return Err("Unknown Date setter.".into()),
        };
        let resets_year = *range.start() == YEAR;
        let wall = components(c, args, parts(old), range, id == js::DATE_PROTO_SET_YEAR)?;
        if ms.is_nan() && !resets_year {
            f64::NAN
        } else if local {
            universal(wall)?
        } else {
            clip(wall)
        }
    };
    let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(receiver) else {
        return Err("Invalid Date receiver.".into());
    };
    words[2] = result.to_bits();
    words[3..5].fill(0);
    Ok(enc_f64(result))
}

struct Date;

#[skathi_macros::aot_class(Date)]
impl Date {
    #[call]
    fn call(c: &mut Calls<'_>, _args: &[u64]) -> Result<u64, String> {
        string(c, &display(now_ms() as i64, js::DATE_PROTO_TO_STRING)?)
    }

    #[constructor]
    fn construct(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let clipped = create_time(c, args)?;
        let header = c.layout.object(Some(class::DATE), vec![], &[])?[0];
        // DateInstance stores an unboxed double followed by two zero-initialized calendar caches.
        let mut words = Words::new(5);
        words[0] = Header::with_kind(header, ty::JS_DATE);
        words[2] = clipped.to_bits();
        let object = c.vm.alloc_native(NativeCell::Object(words))?.bits;
        c.vm.native_cells
            .prototypes
            .insert(object, c.bindings.intrinsics[&PROTOTYPE].bits);
        Ok(object)
    }

    #[method(toPrimitive)]
    fn primitive(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let hint = args.first().copied().unwrap_or(UNDEF);
        if !numbers::is_object(c, receiver) {
            return Err("Date[Symbol.toPrimitive] requires an object receiver.".into());
        }
        let hint = match c.vm.native_cell(hint) {
            Some(NativeCell::String(s)) => s.to_string_lossy(),
            _ => return Err("Date conversion requires a string hint.".into()),
        };
        match hint.as_str() {
            "default" | "string" => numbers::ordinary_primitive(c, receiver, "string"),
            "number" => numbers::ordinary_primitive(c, receiver, "number"),
            _ => Err("Use default, string or number for the Date conversion hint.".into()),
        }
    }

    #[method(toJSON)]
    fn to_json(c: &mut Calls<'_>, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        let object = boxed::object(c, receiver)?;
        let value = numbers::primitive(c, object, "number")?;
        if dec_f64(value).is_some_and(|n| !n.is_finite()) {
            return Ok(NULL);
        }
        let key = c.layout.intern(&c.image, "toISOString")?;
        let iso = objects::get(c, object, key)?
            .filter(|&v| c.callable(v))
            .ok_or("Date.toJSON requires a callable toISOString method.")?;
        c.host_call(iso, object, &[])
    }

    #[static_method]
    fn now(_c: &mut Calls<'_>, _args: &[u64]) -> Result<u64, String> {
        Ok(enc_f64(now_ms()))
    }

    #[static_method(UTC)]
    fn utc(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        Ok(enc_f64(clip(from_components(c, args)?)))
    }

    #[static_method]
    fn parse(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let value = numbers::primitive(c, args.first().copied().unwrap_or(UNDEF), "string")?;
        let text = String::from_utf16_lossy(&c.primitive_units(value)?);
        Ok(enc_f64(parse(&text)?))
    }

    #[method(
        setDate,
        setFullYear,
        setHours,
        setMilliseconds,
        setMinutes,
        setMonth,
        setSeconds,
        setYear
    )]
    fn set_local(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        set(c, id, receiver, args, true)
    }

    #[method(
        setTime,
        setUTCDate,
        setUTCFullYear,
        setUTCHours,
        setUTCMilliseconds,
        setUTCMinutes,
        setUTCMonth,
        setUTCSeconds
    )]
    fn set_utc(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        set(c, id, receiver, args, false)
    }

    #[method(toLocaleDateString, toLocaleString, toLocaleTimeString)]
    fn to_locale(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let ms = time(c, receiver)?;
        if ms.is_nan() {
            return string(c, "Invalid Date");
        }
        let text = locale::date(c, ms, id, args)?;
        string(c, &text)
    }

    #[method(toDateString, toTimeString, toString, toUTCString, toISOString)]
    fn format(c: &mut Calls<'_>, id: u32, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        let ms = time(c, receiver)?;
        if ms.is_nan() {
            return match id {
                js::DATE_PROTO_TO_ISO_STRING => {
                    Err("Invalid time value for Date.toISOString.".into())
                }
                _ => string(c, "Invalid Date"),
            };
        }
        string(c, &display(ms as i64, id)?)
    }

    #[method(getTime, valueOf)]
    fn get_time(c: &mut Calls<'_>, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        Ok(enc_f64(time(c, receiver)?))
    }

    #[method(
        getDate,
        getDay,
        getFullYear,
        getHours,
        getMilliseconds,
        getMinutes,
        getMonth,
        getSeconds,
        getTimezoneOffset,
        getYear
    )]
    fn get_local(c: &mut Calls<'_>, id: u32, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        let ms = time(c, receiver)?;
        if ms.is_nan() {
            return Ok(enc_f64(ms));
        }
        let offset = locale::offset(ms, false)?;
        if id == js::DATE_PROTO_GET_TIMEZONE_OFFSET {
            return Ok(enc_i32(-offset / 60_000));
        }
        field(id, ms as i64 + i64::from(offset))
    }

    #[method(
        getUTCDate,
        getUTCDay,
        getUTCFullYear,
        getUTCHours,
        getUTCMilliseconds,
        getUTCMinutes,
        getUTCMonth,
        getUTCSeconds
    )]
    fn get_utc(c: &mut Calls<'_>, id: u32, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        let ms = time(c, receiver)?;
        if ms.is_nan() {
            return Ok(enc_f64(ms));
        }
        field(id, ms as i64)
    }
}

fn field(id: u32, instant: i64) -> Result<u64, String> {
    let [year, month, date, hour, minute, second, milli] = parts(instant);
    Ok(enc_i32(match id {
        js::DATE_PROTO_GET_DATE | js::DATE_PROTO_GET_UTC_DATE => date,
        js::DATE_PROTO_GET_DAY | js::DATE_PROTO_GET_UTC_DAY => {
            (instant.div_euclid(MS_PER_DAY) + 4).rem_euclid(7)
        }
        js::DATE_PROTO_GET_FULL_YEAR | js::DATE_PROTO_GET_UTC_FULL_YEAR => year,
        js::DATE_PROTO_GET_HOURS | js::DATE_PROTO_GET_UTC_HOURS => hour,
        js::DATE_PROTO_GET_MILLISECONDS | js::DATE_PROTO_GET_UTC_MILLISECONDS => milli,
        js::DATE_PROTO_GET_MINUTES | js::DATE_PROTO_GET_UTC_MINUTES => minute,
        js::DATE_PROTO_GET_MONTH | js::DATE_PROTO_GET_UTC_MONTH => month,
        js::DATE_PROTO_GET_SECONDS | js::DATE_PROTO_GET_UTC_SECONDS => second,
        js::DATE_PROTO_GET_YEAR => year - 1900,
        _ => return Err("Unknown Date field.".into()),
    } as i32))
}

#[skathi_macros::aot_fn]
unsafe fn iso(p: *const *const RuntimeTable, ms: f64) -> u64 {
    // SAFETY: the stub supplies the current instance and an unboxed timestamp.
    let c = unsafe { super::operations::calls(p) };
    if !ms.is_finite() || ms.abs() > calendar::LIMIT {
        return c.fail("Invalid time value for Date.toISOString.".into());
    }
    display(ms as i64, js::DATE_PROTO_TO_ISO_STRING)
        .and_then(|s| string(c, &s))
        .unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn now(_instance: *const *const RuntimeTable) -> f64 {
    now_ms()
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::DATE_NOW] = now as *const ();
    slots[op::DATE_TO_ISO_STRING] = iso as *const ();
    locale::pattern::install(slots);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{entry::tests::fixture, Value};

    #[test]
    fn iso_round_trips_at_both_limits() {
        for ms in [
            -8640000000000000,
            -62167219200000,
            -1,
            0,
            951782400000,
            8640000000000000,
        ] {
            assert_eq!(make(parts(ms)), ms as f64);
            assert_eq!(
                parse(&display(ms, js::DATE_PROTO_TO_ISO_STRING).unwrap()).unwrap(),
                ms as f64
            );
        }
        assert_eq!(
            parse("2024-01-01T03:00:00.0012+03:00").unwrap(),
            1704067200001.
        );
        assert_eq!(parse("1969-12-31T24:00:00Z").unwrap(), 0.);
        for text in [
            "2021-13",
            "2024-02-20T24:01Z",
            "2024-02-20T24:00:00.0001Z",
            "-000000-01-01",
            "1970-01-01T09:00+24:00",
            "Thu Jan 01 1970 03:00:00 GMT+03-9223372036854775808",
            "Thu Jan 01 1970 03:00:00 GMT+03::00",
            "bad",
        ] {
            assert!(parse(text).unwrap().is_nan(), "{text}");
        }
    }

    #[test]
    fn parse_utc_local_and_annotated_time_zones() {
        #[cfg(windows)]
        redjs::icu::initialize().unwrap();
        for ms in [
            -8640000000000000,
            -62167219200000,
            -1000,
            0,
            8640000000000000,
        ] {
            let utc = display(ms, js::DATE_PROTO_TO_UTC_STRING).unwrap();
            assert_eq!(parse(&utc).unwrap(), ms as f64, "{utc}");
        }
        for ms in [-1000, 0, 951782400000, 1710054000000] {
            let local = display(ms, js::DATE_PROTO_TO_STRING).unwrap();
            assert_eq!(parse(&local).unwrap(), ms as f64, "{local}");
        }
        for text in [
            "Thu Jan 01 1970 03:00:00 GMT+0300 (Moscow Standard Time)",
            "31 Dec 1969 20:30 -0330",
            "1970-01-01Z",
        ] {
            assert_eq!(parse(text).unwrap(), 0., "{text}");
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_date_distinguishes_calls_construction_and_prototype_aliases() {
        fixture(
            r#"(name: string) {
                const C = globalThis[name];
                const a = Date(), b = C(0), d = new C(0);
                return typeof a === "string" && typeof b === "string"
                    && Date.parse(a) > 0 && C.parse(b) > 0
                    && d.toGMTString === d.toUTCString
                    && d.toGMTString() === "Thu, 01 Jan 1970 00:00:00 GMT"
                    && d.getTime() === 0 && d instanceof Date
                    && (Reflect.construct(C, [1]) as Date).getTime() === 1;
            }"#,
            |m, f| {
                let name = m.string("Date").unwrap();
                // SAFETY: this fixture takes one string and calls the built-in Date constructor.
                let result = unsafe { m.call(f, &[name]) }.unwrap();
                assert_eq!(result.as_bool(), Some(true));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_date_normalizes_utc_and_clips_mutations() {
        for (src, want) in [
            (
                r#"() { const d = new Date(Date.UTC(0,-1,0,-1)); d.setUTCMonth(13,0); d.setUTCSeconds(-1,-1); return d.toISOString(); }"#,
                "1900-01-31T22:59:58.999Z",
            ),
            (
                r#"() { const d = new Date(8640000000000000); const end = d.toISOString(); const past = d.setUTCMilliseconds(1); return [end, past, d.toString(), JSON.stringify(d), d.setTime(-0.9), 1 / d.valueOf()].join("|"); }"#,
                "+275760-09-13T00:00:00.000Z|NaN|Invalid Date|null|0|Infinity",
            ),
            (
                r#"() { const d = new Date(NaN); d.setUTCFullYear(-1,11,31); return d.toISOString(); }"#,
                "-000001-12-31T00:00:00.000Z",
            ),
            (
                r#"() { const d = new Date(2000,0,1); d["setYear"](2); return [d["getYear"](), d.getFullYear(), d.getMonth(), d.getDate()].join(); }"#,
                "2,1902,0,1",
            ),
        ] {
            fixture(src, |m, f| {
                // SAFETY: the fixture is a closed zero-argument function returning text.
                let result = unsafe { m.call(f, &[]) }.unwrap_or_else(|e| panic!("{src}: {e}"));
                assert_eq!(m.text(&result).unwrap(), want, "{src}");
            });
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_date_round_trips_and_coercion() {
        for (src, want) in [
            (
                r#"() {const d = new Date(-1000); return [Date.parse(d.toString()),Date.parse(d.toUTCString()),Reflect.apply(Date.parse, Date, [d]),d[Symbol.toPrimitive]("number")].join();}"#,
                "-1000,-1000,-1000,-1000",
            ),
            (
                r#"() { const d = new Date(7); d.toString = () => "seven"; return [d[Symbol.toPrimitive]("default"), d[Symbol.toPrimitive]("string"), Number(d),new Date(d).getTime()].join(); }"#,
                "seven,seven,7,7",
            ),
            (
                r#"() { const d = new Date(0); d.toISOString = () => "overridden"; const invalid = new Date(1); invalid.valueOf = () => NaN; return JSON.stringify([d,invalid]); }"#,
                r#"["overridden",null]"#,
            ),
            (
                r#"() { const o = {valueOf: () => 1, toISOString: () => "other"}; return Date.prototype.toJSON.call(o); }"#,
                "other",
            ),
            (
                r#"() { const d = new Date(2024, NaN); const t = d.setMonth(1); d.setFullYear(2001); return [t,d.getFullYear(),d.getMonth(),d.getDate(),Reflect.apply(Date.UTC, Date, [])].join(); }"#,
                "NaN,2001,0,1,NaN",
            ),
        ] {
            fixture(src, |m, f| {
                // SAFETY: the fixture is a closed zero-argument function returning text.
                let result = unsafe { m.call(f, &[]) }.unwrap_or_else(|e| panic!("{src}: {e}"));
                assert_eq!(m.text(&result).unwrap(), want, "{src}");
            });
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_date_mutates_serializes_and_formats() {
        for (src, want) in [
            (
                r#"() { const d = new Date(Date.UTC(99,13,29)); d.setUTCMinutes(61,62,3); return d.toISOString(); }"#,
                "2000-02-29T01:02:02.003Z",
            ),
            (
                r#"() {const d = new Date("1970-01-01T02:00:00+02:00"); d.setUTCDate(0); return JSON.stringify([d,new Date("bad")]);}"#,
                r#"["1969-12-31T00:00:00.000Z",null]"#,
            ),
            (
                r#"() {const d = new Date(2024,1,29,12,30,17,123); d.setMonth(2); d.setHours(15,2); return [d.getFullYear(), d.getMonth(), d.getDate(), d.getHours(),d.getMinutes(), d.getSeconds(), d.getMilliseconds()].join("/");}"#,
                "2024/2/29/15/2/17/123",
            ),
            (
                r#"() {const d = new Date("invalid"); d.setUTCFullYear(2000,1,29); return d.toUTCString();}"#,
                "Tue, 29 Feb 2000 00:00:00 GMT",
            ),
            (
                r#"() {return new Date(0).toLocaleTimeString("ru-RU",{timeZone:"Asia/Kathmandu",hour12:false,hour:"2-digit",minute:"2-digit"});}"#,
                "05:30",
            ),
            (
                r#"() {return (1234.125).toLocaleString("en-US",{useGrouping:false,maximumFractionDigits:2});}"#,
                "1234.13",
            ),
        ] {
            fixture(src, |m, f| {
                // SAFETY: the fixture is a closed zero-argument function returning text.
                let result = unsafe { m.call(f, &[]) }.unwrap_or_else(|e| panic!("{src}: {e}"));
                assert_eq!(m.text(&result).unwrap(), want, "{src}");
            });
        }
    }

    #[test]
    fn calendar_spans_the_time_clip_range() {
        assert_eq!(&parts(-100_000_000 * MS_PER_DAY)[..3], [-271821, 3, 20]);
        assert_eq!(&parts(0)[..3], [1970, 0, 1]);
        assert_eq!(&parts(11016 * MS_PER_DAY)[..3], [2000, 1, 29]);
        assert_eq!(&parts(100_000_000 * MS_PER_DAY)[..3], [275760, 8, 13]);
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_date_now_returns_epoch_milliseconds() {
        for direct in [true, false] {
            let source = if direct {
                "() { return Date.now(); }"
            } else {
                "(key:string) { return Date[key](); }"
            };
            fixture(source, |m, f| {
                let args = if direct {
                    assert!(m.image.uses(op::DATE_NOW));
                    vec![]
                } else {
                    vec![m.string("now").unwrap()]
                };
                let before = now_ms();
                // SAFETY: both entries only query the wall clock.
                let now = unsafe { m.call(f, &args) }.unwrap().as_number().unwrap();
                assert_eq!(now.fract(), 0.);
                assert!((before..=now_ms()).contains(&now));
            });
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_date_utc_fields_before_epoch_and_on_leap_day() {
        fixture(
            "(ms:number) { const d = new Date(ms); return [d.getTime(),d.getUTCFullYear(),d.getUTCMonth(),d.getUTCDate(),d.getUTCDay(),d.getUTCHours(),d.getUTCMinutes(),d.getUTCSeconds(),d.getUTCMilliseconds()]; }",
            |m,f| {
                for (ms,expected) in [
                    (-1.9,[1969,11,31,3,23,59,59,999]),
                    (0.,[1970,0,1,4,0,0,0,0]),
                    (951_868_798_123.,[2000,1,29,2,23,59,58,123]),
                ] {
                    // SAFETY: the entry constructs a Date from a timestamp and reads numeric fields.
                    let result = unsafe {m.call(f,&[Value::number(ms)])}.unwrap();
                    let Some(NativeCell::Array(a))=m.vm.native_cell(result.bits) else {panic!("Expected UTC fields");};
                    let mut fields=a.elements().map(|v|dec_f64(v).unwrap());
                    assert_eq!(fields.next(),Some(ms.trunc()));
                    assert_eq!(fields.collect::<Vec<_>>(),expected.map(f64::from));
                }
            }
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_date_pads_the_shifted_weather_clock() {
        fixture(
            r#"(t:number,offset:number) { const d = new Date((t+offset)*1000); return String(d.getUTCHours()).padStart(2,"0")+":"+String(d.getUTCMinutes()).padStart(2,"0"); }"#,
            |m, f| {
                assert!(m.image.uses(op::STRING_PAD));
                // SAFETY: the entry reads UTC hour and minute fields and pads their decimal strings.
                let result =
                    unsafe { m.call(f, &[Value::number(300.), Value::number(3600.)]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "01:05");
            },
        );
    }
}
