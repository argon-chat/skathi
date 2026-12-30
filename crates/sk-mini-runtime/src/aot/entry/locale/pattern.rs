use super::super::{date, operations::calls, Calls, NativeCell, RuntimeTable};
use crate::aot::abi::{class, js, op};
use crate::aot::cell::Words;
use redjs::webapi::util::{dec_f64, enc_bool, enc_f64, NULL, UNDEF};

const REQUESTS: usize = 58;
const HEADER_SIZE: usize = 20;
const INVALID: &str = "Invalid AOT formatting request. Rebuild the image.";

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        self.0.split_off(..n).ok_or_else(|| INVALID.into())
    }

    fn byte(&mut self) -> Result<u8, String> {
        Ok(self.bytes(1)?[0])
    }

    fn text(&mut self) -> Result<&'a str, String> {
        let len = u16::from_le_bytes(self.bytes(2)?.try_into().unwrap());
        std::str::from_utf8(self.bytes(len.into())?).map_err(|_| INVALID.into())
    }

    fn arguments(mut self, c: &mut Calls<'_>) -> Result<[u64; 2], String> {
        const STRING: u8 = 0;
        const BOOLEAN: u8 = 1;
        const NUMBER: u8 = 2;

        let tag = self.text()?;
        let locale = if tag.is_empty() {
            UNDEF
        } else {
            c.vm.alloc_native(NativeCell::string(tag))?.bits
        };
        match self.byte()? {
            0 => return Ok([locale, UNDEF]),
            1 => {}
            _ => return Err(INVALID.into()),
        }
        let options = c.new_object(NULL)?;
        for _ in 0..self.byte()? {
            let kind = self.byte()?;
            let key = c.layout.intern(&c.image, self.text()?)?;
            let item = match kind {
                STRING => c.vm.alloc_native(NativeCell::string(self.text()?))?.bits,
                BOOLEAN => enc_bool(self.byte()? != 0),
                NUMBER => enc_f64(f64::from_le_bytes(self.bytes(8)?.try_into().unwrap())),
                _ => return Err(INVALID.into()),
            };
            super::objects::store(c, options, key, item)?;
        }
        Ok([locale, options])
    }
}

fn request(data: &[u8]) -> Result<(u32, Reader<'_>), String> {
    const DATE: u8 = 0;
    const NUMBER: u8 = 1;
    const DATE_ONLY: u8 = 0;
    const TIME_ONLY: u8 = 1;
    const DATE_TIME: u8 = 2;
    const METHOD_MASK: u8 = 0xf;

    let header = data.get(..HEADER_SIZE).ok_or(INVALID)?;
    let method = match (header[0], header[3] & METHOD_MASK) {
        (DATE, DATE_ONLY) if header[3] >> 4 == DATE_TIME => js::INTL_DATE_TIME_FORMAT,
        (DATE, DATE_ONLY) => js::DATE_PROTO_TO_LOCALE_DATE_STRING,
        (DATE, TIME_ONLY) => js::DATE_PROTO_TO_LOCALE_TIME_STRING,
        (DATE, DATE_TIME) => js::DATE_PROTO_TO_LOCALE_STRING,
        (NUMBER, _) => js::NUMBER_PROTO_TO_LOCALE_STRING,
        _ => return Err(INVALID.into()),
    };
    // Skip the compiler's ICU pattern and replay its original locale and options with the host's data.
    let offset = usize::from(u16::from_le_bytes([header[6], header[7]]));
    if offset < HEADER_SIZE {
        return Err(INVALID.into());
    }
    Ok((method, Reader(data.get(offset..).ok_or(INVALID)?)))
}

fn render(c: &mut Calls<'_>, offset: u32, value: u64) -> Result<u64, String> {
    let data = c.image.records(REQUESTS, size_of::<u32>())?;
    let (method, reader) = request(data.get(offset as usize..).ok_or(INVALID)?)?;
    // A null result asks the image to perform the ordinary method call.
    let supported = if method == js::NUMBER_PROTO_TO_LOCALE_STRING {
        dec_f64(value).is_some()
    } else {
        date::time(c, value).is_ok()
    };
    if !supported {
        return Ok(NULL);
    }
    let args = reader.arguments(c)?;
    c.intrinsic(method, value, &args)
}

type Ptr = *const *const RuntimeTable;

pub(in crate::aot) struct Formatter {
    method: u32,
    handle: super::Owned,
}

impl Formatter {
    fn prepare(c: &mut Calls<'_>, method: u32, args: &[u64]) -> Result<Self, String> {
        let handle = if method == js::NUMBER_PROTO_TO_LOCALE_STRING {
            super::number::prepare(c, args)?
        } else {
            super::calendar::prepare(c, method, args, true)?
        };
        Ok(Self { method, handle })
    }

    fn number(&self) -> bool {
        self.method == js::NUMBER_PROTO_TO_LOCALE_STRING
    }

    fn render(&self, value: f64) -> Result<String, String> {
        if self.number() {
            super::number::render(&self.handle, &super::numbers::intl_number(value))
        } else if value.is_finite() && value.abs() <= 8.64e15 {
            super::calendar::render(&self.handle, value.trunc())
        } else {
            Err("DateTimeFormat requires a valid date.".into())
        }
    }

    fn allocate(self, c: &mut Calls<'_>, locale: u64) -> Result<u64, String> {
        let (kind, proto) = if self.number() {
            (class::INTL_NUMBER_FORMAT, js::INTL_NUMBER_FORMAT_PROTOTYPE)
        } else {
            (
                class::INTL_DATE_TIME_FORMAT,
                js::INTL_DATE_TIME_FORMAT_PROTOTYPE,
            )
        };
        let mut words = Words::new(4);
        words[0] = c.layout.object(Some(kind), Vec::new(), &[])?[0];
        words[2] = locale;
        let object = c.vm.alloc_native(NativeCell::Object(words))?.bits;
        c.vm.native_cells
            .prototypes
            .insert(object, c.bindings.intrinsics[&proto].bits);
        c.vm.native_cells.formatters.insert(object, self);
        Ok(object)
    }
}

#[skathi_macros::aot_class(Intl)]
impl Formatter {}

#[skathi_macros::aot_class(IntlNumberFormat, IntlDateTimeFormat)]
impl Formatter {
    #[constructor]
    #[call]
    fn construct(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        let method = if id == js::INTL_NUMBER_FORMAT {
            js::NUMBER_PROTO_TO_LOCALE_STRING
        } else {
            js::INTL_DATE_TIME_FORMAT
        };
        Self::prepare(c, method, args)?.allocate(c, UNDEF)
    }

    #[getter]
    fn format(c: &mut Calls<'_>, id: u32, object: u64, _: &[u64]) -> Result<u64, String> {
        let function = id & !super::super::host::GETTER;
        let Some(formatter) = c.vm.native_cells.formatters.get(&object) else {
            return Err("Expected an Intl formatter receiver.".into());
        };
        if formatter.number() != (function == js::INTL_NUMBER_FORMAT_PROTO_FORMAT) {
            return Err("Incompatible Intl formatter receiver.".into());
        }
        let Some(NativeCell::Object(words)) = c.vm.native_cell(object) else {
            return Err(INVALID.into());
        };
        if words[3] != 0 {
            return Ok(words[3]);
        }
        let bound = c.bind_method(c.bindings.intrinsics[&function].bits, &[object])?;
        // The compiled accessor verifies BoundFunction class identity before calling it.
        let structure = c.layout.object(Some(class::BOUND_FUNCTION), vec![], &[])?[0] as u32;
        if let Some(NativeCell::Bound(words)) = c.vm.native_cell_mut(bound) {
            words[0] = (words[0] & !u64::from(u32::MAX)) | u64::from(structure);
        }
        let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(object) else {
            return Err(INVALID.into());
        };
        words[3] = bound;
        c.vm.native_store(object);
        Ok(bound)
    }
}

impl super::super::Instance<'_> {
    pub(in crate::aot::entry) fn bind_intl(&mut self) -> Result<(), String> {
        for (class, function) in [
            (
                &crate::aot::abi::builtin::IntlNumberFormat,
                js::INTL_NUMBER_FORMAT_PROTO_FORMAT,
            ),
            (
                &crate::aot::abi::builtin::IntlDateTimeFormat,
                js::INTL_DATE_TIME_FORMAT_PROTO_FORMAT,
            ),
        ] {
            self.member(js::INTL, class.name, class.id)?;
            let method = self.native_function(false, crate::engine::U)?;
            self.bindings.intrinsics.insert(function, method);
            self.bindings.handlers.insert(function, bound_format);
        }
        Ok(())
    }
}

fn bound_format(c: &mut Calls<'_>, id: u32, object: u64, args: &[u64]) -> Result<u64, String> {
    let number = id == js::INTL_NUMBER_FORMAT_PROTO_FORMAT;
    let value = args.first().copied().unwrap_or(UNDEF);
    let value = if !number && value == UNDEF {
        c.intrinsic(js::DATE_NOW, UNDEF, &[])?
    } else {
        super::numbers::primitive(c, value, "number")?
    };
    let formatter = c.vm.native_cells.formatters.get(&object).ok_or(INVALID)?;
    if number != formatter.number() {
        return Err(INVALID.into());
    }
    let text = match (number, c.vm.native_cell(value)) {
        (true, Some(NativeCell::BigInt(words))) => super::number::render(
            &formatter.handle,
            &super::super::bigint::read(words).to_string(),
        )?,
        (true, Some(NativeCell::String(s))) => super::number::render(
            &formatter.handle,
            &super::numbers::intl_string(&s.to_string_lossy()),
        )?,
        _ => formatter.render(super::numbers::number(c, value)?)?,
    };
    Ok(c.vm.alloc_native(NativeCell::string(&text))?.bits)
}

fn formatter(c: &mut Calls<'_>, offset: u32) -> Result<u64, String> {
    let data = c.image.records(REQUESTS, 4)?;
    let (method, reader) = request(data.get(offset as usize..).ok_or(INVALID)?)?;
    let args = reader.arguments(c)?;
    Formatter::prepare(c, method, &args)?.allocate(c, args[0])
}

#[skathi_macros::aot_fn]
unsafe fn new_formatter(p: Ptr, offset: u32) -> u64 {
    // SAFETY: the request belongs to the active image.
    let c = unsafe { calls(p) };
    formatter(c, offset).unwrap_or_else(|e| c.fail(e))
}

fn configure(c: &mut Calls<'_>, object: u64, options: u64) -> Result<(), String> {
    let method =
        c.vm.native_cells
            .formatters
            .get(&object)
            .ok_or(INVALID)?
            .method;
    let Some(NativeCell::Object(words)) = c.vm.native_cell(object) else {
        return Err(INVALID.into());
    };
    let formatter = Formatter::prepare(c, method, &[words[2], options])?;
    c.vm.native_cells.formatters.insert(object, formatter);
    Ok(())
}

#[skathi_macros::aot_fn]
unsafe fn setup(p: Ptr, object: u64, options: u64) -> u64 {
    // SAFETY: the formatter is rooted until the options have been installed.
    let c = unsafe { calls(p) };
    if let Err(e) = configure(c, object, options) {
        c.fail(e);
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn formatted<const NUMBER: bool>(p: Ptr, object: u64, value: f64) -> u64 {
    // SAFETY: the caller holds the formatter live. A null result retries the generic operation.
    let c = unsafe { calls(p) };
    let Some(formatter) = c.vm.native_cells.formatters.get(&object) else {
        return 0;
    };
    if NUMBER != formatter.number() {
        return 0;
    }
    formatter
        .render(value)
        .and_then(|text| c.vm.alloc_native(NativeCell::string(&text)))
        .map_or(0, |v| v.bits)
}
pub(in crate::aot::entry) fn install(slots: &mut [*const (); crate::aot::ENTRY_COUNT]) {
    slots[op::FORMAT_WITH_PATTERN] = format as *const ();
    slots[op::NEW_FORMATTER_WITH_PATTERN] = new_formatter as *const ();
    slots[op::SET_UP_FORMATTER_WITH_OPTIONS] = setup as *const ();
    slots[op::FORMAT_DATE_TIME] = formatted::<false> as *const ();
    slots[op::FORMAT_NUMBER] = formatted::<true> as *const ();
}

#[skathi_macros::aot_fn]
unsafe fn format(p: *const *const RuntimeTable, request: u32, value: u64) -> u64 {
    // SAFETY: the stub holds the value and the immutable pattern request alive.
    let c = unsafe { calls(p) };
    render(c, request, value).unwrap_or_else(|e| c.fail(e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        abi::op,
        entry::{callbacks, tests::fixture},
        Value,
    };

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn number_format_preserves_mathematical_values_and_even_ties() {
        fixture(
            r#"(n: number, negative: number, zero: number, tag: string) {
            const options = {useGrouping:false,maximumFractionDigits:100};
            const f = new Intl.NumberFormat(tag, options);
            const amount = f.format as (value: unknown) => string;
            return [n.toLocaleString(tag, options), f.format(n), amount(negative), amount(zero),
                f.format("9007199254740993"), amount(" +9.007199254740993e15 "),
                amount("0x20000000000001"), amount(9007199254740993n),
                amount("-.5"), amount("-0"), amount(""), amount("1.2e1000"), amount("12e"),
                amount({valueOf() {return "9007199254740993.125";}})
            ].join("|");
        }"#,
            |m, f| {
                let n = 956896999154885.25;
                let args = [
                    Value::number(n),
                    Value::number(-n),
                    Value::number(-0.),
                    m.string("en").unwrap(),
                ];
                // SAFETY: the primitive arguments are rooted for the synchronous formatter calls.
                let value = unsafe { m.call(f, &args) }.unwrap();
                assert_eq!(
                    m.text(&value).unwrap(),
                    "956896999154885.2|956896999154885.2|-956896999154885.2|-0|\
                     9007199254740993|9007199254740993|9007199254740993|9007199254740993|\
                     -0.5|-0|0|∞|NaN|9007199254740993.125"
                );
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn intl_constructors_and_detached_format_keep_their_options() {
        fixture(
            r#"(n:number, tag:string) {
            const options={minimumFractionDigits:2,useGrouping:false};
            const numbers=new Intl.NumberFormat(tag, options);
            const dates=new Intl.DateTimeFormat("en-US",{timeZone:"UTC",year:"numeric"});
            const amount=numbers.format, year=dates.format;
            options.minimumFractionDigits=0;
            return [numbers.format(n),dates.format(new Date(0)),amount(n+1),year(Date.UTC(2025,0,1)),
                amount===numbers.format,year===dates.format,
                new Intl.NumberFormat("en-US",{style:"percent"}).format(0.25),
                Intl.DateTimeFormat(tag,{timeZone:"UTC",year:"numeric"}).format(0)].join("|");
        }"#,
            |m, f| {
                let args = [Value::number(1234.5), m.string("en-US").unwrap()];
                // SAFETY: the two arguments and compiled formatter fixture are live.
                let value = unsafe { m.call(f, &args) }.unwrap();
                m.collect(true);
                assert_eq!(
                    m.text(&value).unwrap(),
                    "1234.50|1970|1235.50|2025|true|true|25%|1970"
                );
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn detached_formatters_survive_gc_and_read_options_once() {
        fixture(
            r#"(prev: Array<(value:number)=>string>|null, tag:string, n:number) {
            if (prev) return [prev[0](n),prev[1](n),globalThis.reads].join("|");
            globalThis.reads=0;
            const number=Intl.NumberFormat(tag, {
                get minimumFractionDigits(){globalThis.reads++;return 2;}, useGrouping:false
            });
            const date=new Intl.DateTimeFormat(tag,{timeZone:"UTC",year:"numeric"});
            return [number.format,date.format];
        }"#,
            |m, f| {
                let args = [Value::NULL, m.string("en-US").unwrap(), Value::number(0.)];
                // SAFETY: this fixture creates and invokes two bound functions from its own image.
                let pair = unsafe { m.call(f, &args) }.unwrap();
                for (n, expected) in [
                    (-0., "-0.00|1970|1"),
                    (1_735_689_600_000., "1735689600000.00|2025|1"),
                ] {
                    m.collect(true);
                    let args = [pair.clone(), Value::UNDEFINED, Value::number(n)];
                    // SAFETY: the pair roots both detached functions across collection.
                    let output = unsafe { m.call(f, &args) }.unwrap();
                    assert_eq!(m.text(&output).unwrap(), expected);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn formatter_slots_use_real_requests_and_keep_state_after_collection() {
        fixture(
            r#"(n:number){
            return [n.toLocaleString("en-US",{useGrouping:false,minimumFractionDigits:2}),
                new Date(n).toLocaleDateString("en-US",{timeZone:"UTC",year:"numeric"})];
        }"#,
            |m, _| {
                let data = m.image.records(REQUESTS, 4).unwrap();
                let find = |id| {
                    (0..data.len())
                        .step_by(4)
                        .find(|&at| {
                            let Ok((method, mut reader)) = request(&data[at..]) else {
                                return false;
                            };
                            method == id && reader.text().ok() == Some("en-US")
                        })
                        .unwrap() as u32
                };
                let number_request = find(js::NUMBER_PROTO_TO_LOCALE_STRING);
                let date_request = find(js::DATE_PROTO_TO_LOCALE_DATE_STRING);
                // SAFETY: the instance remains pinned until all calls and collections finish.
                unsafe { m.context() };
                let (amount, date) = callbacks::with_frame(&mut m.vm, |c| {
                    // SAFETY: the offsets refer to validated requests in this image.
                    let amount =
                        c.run_native(|p| unsafe { new_formatter(p.cast(), number_request) })?;
                    let date =
                        c.run_native(|p| unsafe { new_formatter(p.cast(), date_request) })?;
                    Ok((
                        c.vm.native_cells.root(amount)?,
                        c.vm.native_cells.root(date)?,
                    ))
                })
                .unwrap();
                for (ms, n, year, expected) in [
                    (0., 1.5, "1970", "1.50"),
                    (1_735_689_600_000., 0.125, "2025", "13%"),
                ] {
                    if ms != 0. {
                        let style = m.string("percent").unwrap();
                        let opts = m.object(&[("style", style)]).unwrap();
                        // SAFETY: both handles are rooted until the option values are copied.
                        callbacks::with_frame(&mut m.vm, |c| {
                            c.run_native(|p| unsafe { setup(p.cast(), amount.bits, opts.bits) })
                        })
                        .unwrap();
                    }
                    m.collect(true);
                    let (number, text) = callbacks::with_frame(&mut m.vm, |c| {
                        // SAFETY: the two rooted formatters belong to this image.
                        let a = c.run_native(|p| unsafe {
                            formatted::<true>(p.cast(), amount.bits, n)
                        })?;
                        let d = c.run_native(|p| unsafe {
                            formatted::<false>(p.cast(), date.bits, ms)
                        })?;
                        Ok((c.vm.native_cells.root(a)?, c.vm.native_cells.root(d)?))
                    })
                    .unwrap();
                    assert_eq!(m.text(&number).unwrap(), expected);
                    assert_eq!(m.text(&text).unwrap(), year);
                }
                drop((amount, date));
                m.collect(true);
                assert!(m.vm.native_cells.formatters.is_empty());
            },
        );
    }

    #[test]
    fn rejects_truncated_patterns() {
        assert!(request(&[0; HEADER_SIZE - 1]).is_err());
        let mut header = [0; HEADER_SIZE];
        assert!(request(&header).is_err());
        header[6] = HEADER_SIZE as u8 + 1;
        assert!(request(&header).is_err());
        assert!(Reader(&[2, 0, b'x']).text().is_err());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn bundled_icu_selects_the_same_locale_for_patterns_and_dynamic_calls() {
        const FULL: &str = "SK_TEST_FULL_ICU";
        let full = cfg!(target_os = "macos") || std::env::var_os(FULL).is_some();
        #[cfg(windows)]
        if full {
            let bytes = std::fs::read(env!("SK_ICU_FULL_DATA")).unwrap();
            let storage = vec![0u8; bytes.len() + 15].leak();
            let start = storage.as_ptr().align_offset(16);
            let data = &mut storage[start..start + bytes.len()];
            data.copy_from_slice(&bytes);
            redjs::icu::set_common_data(data).unwrap();
        }
        if full {
            fixture(
                r#"(tag: string) {
                    const d = new Date(0);
                    return [
                        d.toLocaleTimeString("ja-JP", {hour:"numeric",hour12:true,timeZone:"UTC"}),
                        new Intl.DateTimeFormat(tag, {hour:"numeric",hourCycle:"h23",hour12:true,timeZone:"UTC"}).format(d),
                        d.toLocaleTimeString("en-US-u-hc-h11", {hour:"numeric",hour12:true,timeZone:"UTC"}),
                    ].join("|");
                }"#,
                |m, f| {
                    let tag = m.string("ja-JP-u-hc-h12").unwrap();
                    // SAFETY: the locale is rooted until the fixture finishes.
                    let value = unsafe { m.call(f, &[tag]) }.unwrap();
                    let output = m.text(&value).unwrap();
                    assert!(output.starts_with("午前0時|午前0時|12"), "{output}");
                },
            );
        }
        fixture(
            r#"(n: number, tag: string) {
            const date = new Date(0);
            const tags = ["zz"];
            tags[2] = tag;
            return [
                date.toLocaleDateString("de-DE", {month:"long", timeZone:"UTC"}),
                date.toLocaleDateString(tag, {month:"long", timeZone:"UTC"}),
                n.toLocaleString("de-DE"),
                n.toLocaleString(tag),
                date.toLocaleDateString("ru-RU", {month:"long", timeZone:"UTC"}),
                "ä".localeCompare("z", "sv"),
                n.toLocaleString(["zz-ZZ",tag]),
                date.toLocaleDateString(tags, {month:"long",timeZone:"UTC"}),
                "I".toLocaleLowerCase(["zz", "tr"]),
                date.toLocaleTimeString("en-US", {timeStyle:"short",hourCycle:"h24",timeZone:"UTC"}),
                n.toLocaleString(tag, {numberingSystem:"foobar"}),
            ].join("|");
        }"#,
            |m, f| {
                assert!(m.image.uses(op::FORMAT_WITH_PATTERN));
                let args = [Value::number(1234.5), m.string("de-DE").unwrap()];
                // SAFETY: the fixture holds the inputs alive for each formatting operation.
                let value = unsafe { m.call(f, &args) }.unwrap();
                m.collect(true);
                let result = m.text(&value).unwrap();
                if full {
                    assert_eq!(
                        result,
                        "Januar|Januar|1.234,5|1.234,5|январь|1|1.234,5|Januar|i|24:00|1.234,5"
                    );
                } else {
                    assert_eq!(
                        result,
                        "M01|M01|1,234.5|1,234.5|M01|-1|1,234.5|M01|i|24:00|1,234.5"
                    );
                }
            },
        );
        if !full {
            // ICU selects its data once per process, before the first instance.
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    std::thread::current().name().unwrap(),
                ])
                .env(FULL, "1")
                .status()
                .unwrap();
            assert!(status.success());
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn repeated_number_and_date_requests_use_the_same_options_as_dynamic_methods() {
        fixture(
            r#"(n: number, tag: string) {
            const d = new Date(n);
            return [
                d.toLocaleTimeString("en-US", {hour12:false, hour:"2-digit", minute:"2-digit", timeZone:"Asia/Kathmandu"}),
                d.toLocaleTimeString(tag, {hour12:false, hour:"2-digit", minute:"2-digit", timeZone:"Asia/Kathmandu"}),
                n.toLocaleString("en-US", {useGrouping:false, minimumFractionDigits:2}),
                n.toLocaleString(tag, {useGrouping:false, minimumFractionDigits:2})
            ].join("|");
        }"#,
            |m, f| {
                assert!(m.image.uses(op::FORMAT_WITH_PATTERN));
                for (n, expected) in [
                    (0., "05:30|05:30|0.00|0.00"),
                    (-0., "05:30|05:30|-0.00|-0.00"),
                    (1234.5, "05:30|05:30|1234.50|1234.50"),
                ] {
                    let args = [Value::number(n), m.string("en-US").unwrap()];
                    // SAFETY: both arguments are rooted while the compiled fixture formats them.
                    let value = unsafe { m.call(f, &args) }.unwrap();
                    m.collect(true);
                    assert_eq!(m.text(&value).unwrap(), expected);
                }
            },
        );
    }
}
