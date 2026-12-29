use super::{check, digits, formatting_locale, option, output, owned, text, Calls, Handle, UNDEF};
use std::ffi::{c_char, CStr};

unsafe extern "C" {
    #[link_name = concat!("unumf_openForSkeletonAndLocale_", env!("SK_ICU_MAJOR"))]
    fn formatter_open(
        skeleton: *const u16,
        len: i32,
        locale: *const c_char,
        status: *mut i32,
    ) -> Handle;
    #[link_name = concat!("unumf_close_", env!("SK_ICU_MAJOR"))]
    fn formatter_close(formatter: Handle);
    #[link_name = concat!("unumf_openResult_", env!("SK_ICU_MAJOR"))]
    fn result_open(status: *mut i32) -> Handle;
    #[link_name = concat!("unumf_closeResult_", env!("SK_ICU_MAJOR"))]
    fn result_close(result: Handle);
    #[link_name = concat!("unumf_formatDecimal_", env!("SK_ICU_MAJOR"))]
    fn format_decimal(
        fmt: Handle,
        decimal: *const c_char,
        len: i32,
        result: Handle,
        status: *mut i32,
    );
    #[link_name = concat!("unumf_resultToString_", env!("SK_ICU_MAJOR"))]
    fn result_string(result: Handle, out: *mut u16, size: i32, status: *mut i32) -> i32;
    #[link_name = concat!("ucurr_getDefaultFractionDigits_", env!("SK_ICU_MAJOR"))]
    fn currency_digits(currency: *const u16, status: *mut i32) -> i32;
    #[link_name = concat!("unumsys_openByName_", env!("SK_ICU_MAJOR"))]
    fn system_open(name: *const c_char, status: *mut i32) -> Handle;
    #[link_name = concat!("unumsys_close_", env!("SK_ICU_MAJOR"))]
    fn system_close(system: Handle);
    #[link_name = concat!("unumsys_isAlgorithmic_", env!("SK_ICU_MAJOR"))]
    fn algorithmic(system: Handle) -> i8;
    #[link_name = concat!("unumsys_getRadix_", env!("SK_ICU_MAJOR"))]
    fn radix(system: Handle) -> i32;
}

pub(super) fn supports_system(name: &CStr) -> Result<bool, String> {
    const U_UNSUPPORTED_ERROR: i32 = 16;
    let mut status = 0;
    // SAFETY: name is terminated and the opened numbering system outlives both queries.
    unsafe {
        let system = system_open(name.as_ptr(), &mut status);
        if status == U_UNSUPPORTED_ERROR && system.is_null() {
            return Ok(false);
        }
        let system = owned(system, status, system_close)?;
        Ok(algorithmic(system.0) == 0 && radix(system.0) == 10)
    }
}

fn currency_precision(currency: &str) -> Result<usize, String> {
    let code = currency.encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut status = 0;
    // SAFETY: the three-letter code is terminated and held through the call.
    let digits = unsafe { currency_digits(code.as_ptr(), &mut status) };
    check(status)?;
    usize::try_from(digits).map_err(|_| "Invalid currency precision.".into())
}

fn valid_unit(unit: &str) -> bool {
    let simple = |name| {
        matches!(
            name,
            "acre"
                | "bit"
                | "byte"
                | "celsius"
                | "centimeter"
                | "day"
                | "degree"
                | "fahrenheit"
                | "fluid-ounce"
                | "foot"
                | "gallon"
                | "gigabit"
                | "gigabyte"
                | "gram"
                | "hectare"
                | "hour"
                | "inch"
                | "kilobit"
                | "kilobyte"
                | "kilogram"
                | "kilometer"
                | "liter"
                | "megabit"
                | "megabyte"
                | "meter"
                | "microsecond"
                | "mile"
                | "mile-scandinavian"
                | "milliliter"
                | "millimeter"
                | "millisecond"
                | "minute"
                | "month"
                | "nanosecond"
                | "ounce"
                | "percent"
                | "petabyte"
                | "pound"
                | "second"
                | "stone"
                | "terabit"
                | "terabyte"
                | "week"
                | "yard"
                | "year"
        )
    };
    match unit.split_once("-per-") {
        None => simple(unit),
        Some((a, b)) => simple(a) && simple(b),
    }
}

fn precision(
    c: &mut Calls<'_>,
    opts: u64,
    defaults: (usize, usize),
    compact: bool,
    spec: &mut String,
) -> Result<(), String> {
    if let Some(n) = digits(c, opts, "minimumIntegerDigits", 1, 21)? {
        spec.push_str(" integer-width/*");
        spec.push_str(&"0".repeat(n));
    }
    let min = digits(c, opts, "minimumFractionDigits", 0, 100)?;
    let max = digits(c, opts, "maximumFractionDigits", 0, 100)?;
    let min_s = digits(c, opts, "minimumSignificantDigits", 1, 21)?;
    let max_s = digits(c, opts, "maximumSignificantDigits", 1, 21)?;
    let increment = digits(c, opts, "roundingIncrement", 1, 5000)?.unwrap_or(1);
    if !matches!(
        increment,
        1 | 2 | 5 | 10 | 20 | 25 | 50 | 100 | 200 | 250 | 500 | 1000 | 2000 | 2500 | 5000
    ) {
        return Err("Invalid roundingIncrement.".into());
    }
    spec.push_str(match text(c, opts, "roundingMode")?.as_deref() {
        Some("ceil") => " rounding-mode-ceiling",
        Some("floor") => " rounding-mode-floor",
        Some("expand") => " rounding-mode-up",
        Some("trunc") => " rounding-mode-down",
        Some("halfCeil") => " rounding-mode-half-ceiling",
        Some("halfFloor") => " rounding-mode-half-floor",
        Some("halfEven") => " rounding-mode-half-even",
        Some("halfTrunc") => " rounding-mode-half-down",
        Some("halfExpand") | None => " rounding-mode-half-up",
        _ => return Err("Invalid roundingMode.".into()),
    });
    let significant = min_s.is_some() || max_s.is_some();
    let compact_default = compact && !significant && min.is_none() && max.is_none();
    let priority = match text(c, opts, "roundingPriority")?.as_deref() {
        Some("morePrecision") => Some('r'),
        Some("lessPrecision") => Some('s'),
        Some("auto") | None => None,
        _ => return Err("Invalid roundingPriority.".into()),
    };
    let lo = min.unwrap_or(defaults.0.min(max.unwrap_or(defaults.0)));
    let hi = max.unwrap_or(if increment == 1 {
        defaults.1.max(lo)
    } else {
        defaults.0.max(lo)
    });
    let (lo_s, hi_s) = (min_s.unwrap_or(1), max_s.unwrap_or(21));
    if lo_s > hi_s || (priority.is_some() || !significant) && lo > hi {
        return Err("Minimum digits must not exceed maximum digits.".into());
    }
    if increment != 1 {
        if lo != hi || priority.is_some() || significant || compact_default {
            return Err("roundingIncrement requires a fixed number of fraction digits.".into());
        }
        let mut amount = format!("{increment:0width$}", width = hi + 1);
        if hi != 0 {
            amount.insert(amount.len() - hi, '.');
        }
        spec.push_str(" precision-increment/");
        spec.push_str(&amount);
    } else if compact_default && priority.is_none() {
        spec.push_str(" ./@#r");
    } else {
        spec.push(' ');
        if priority.is_some() || !significant {
            spec.push('.');
            spec.push_str(&"0".repeat(lo));
            spec.push_str(&"#".repeat(hi - lo));
        }
        if priority.is_some() {
            spec.push('/');
        }
        if priority.is_some() || significant {
            spec.push_str(&"@".repeat(lo_s));
            spec.push_str(&"#".repeat(hi_s - lo_s));
        }
        if let Some(letter) = priority {
            spec.push(letter);
        }
    }
    match text(c, opts, "trailingZeroDisplay")?.as_deref() {
        Some("stripIfInteger") => spec.push_str("/w"),
        Some("auto") | None => {}
        _ => return Err("Invalid trailingZeroDisplay.".into()),
    }
    Ok(())
}

struct NumberOptions {
    spec: String,
    defaults: (usize, usize),
    accounting: bool,
    compact: bool,
}

fn number_options(c: &mut Calls<'_>, opts: u64) -> Result<NumberOptions, String> {
    let style = text(c, opts, "style")?;
    let style = style.as_deref().unwrap_or("decimal");
    if !matches!(style, "decimal" | "percent" | "currency" | "unit") {
        return Err("Use decimal, percent, currency or unit for the number style.".into());
    }
    let currency = text(c, opts, "currency")?.map(|code| code.to_ascii_uppercase());
    if currency
        .as_ref()
        .is_some_and(|code| code.len() != 3 || !code.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return Err("Use a three-letter currency code.".into());
    }
    let mut spec = String::new();
    let mut defaults = (0, 3);
    if style == "currency" {
        let code = currency
            .as_deref()
            .ok_or("Currency formatting requires a currency code.")?;
        let digits = currency_precision(code)?;
        defaults = (digits, digits);
        spec.push_str("currency/");
        spec.push_str(code);
    } else if style == "percent" {
        defaults = (0, 0);
        spec.push_str("percent scale/100");
    }
    let currency_width = match text(c, opts, "currencyDisplay")?.as_deref() {
        Some("code") => " unit-width-iso-code",
        Some("name") => " unit-width-full-name",
        Some("narrowSymbol") => " unit-width-narrow",
        None | Some("symbol") => "",
        _ => return Err("Invalid currencyDisplay.".into()),
    };
    let accounting = match text(c, opts, "currencySign")?.as_deref() {
        None | Some("standard") => false,
        Some("accounting") => style == "currency",
        _ => return Err("Invalid currencySign.".into()),
    };
    if style == "currency" {
        spec.push_str(currency_width);
    }
    let unit = text(c, opts, "unit")?;
    if unit.as_deref().is_some_and(|name| !valid_unit(name)) {
        return Err("Use a valid unit for unit formatting.".into());
    }
    if style == "unit" {
        let name = unit.as_deref().ok_or("Unit formatting requires a unit.")?;
        spec.push_str("unit/");
        spec.push_str(name);
    }
    let unit_width = match text(c, opts, "unitDisplay")?.as_deref() {
        None | Some("short") => " unit-width-short",
        Some("narrow") => " unit-width-narrow",
        Some("long") => " unit-width-full-name",
        _ => return Err("Invalid unitDisplay.".into()),
    };
    if style == "unit" {
        spec.push_str(unit_width);
    }
    let notation = text(c, opts, "notation")?;
    let compact = match notation.as_deref() {
        None | Some("standard") => false,
        Some("scientific") => {
            spec.push_str(" scientific");
            false
        }
        Some("engineering") => {
            spec.push_str(" engineering");
            false
        }
        Some("compact") => true,
        _ => return Err("Invalid number notation.".into()),
    };
    if style == "currency" && !matches!(notation.as_deref(), None | Some("standard")) {
        defaults = (0, 3);
    }
    Ok(NumberOptions {
        spec,
        defaults,
        accounting,
        compact,
    })
}

pub(in super::super) fn number(
    c: &mut Calls<'_>,
    decimal: &str,
    args: &[u64],
) -> Result<String, String> {
    let formatter = prepare(c, args)?;
    render(&formatter, decimal)
}

pub(super) fn prepare(c: &mut Calls<'_>, args: &[u64]) -> Result<super::Owned, String> {
    let opts = args.get(1).copied().unwrap_or(UNDEF);
    let loc = formatting_locale(c, args.first().copied().unwrap_or(UNDEF), opts, false)?;
    let NumberOptions {
        mut spec,
        defaults,
        accounting,
        compact,
    } = number_options(c, opts)?;
    precision(c, opts, defaults, compact, &mut spec)?;
    let compact_width = match text(c, opts, "compactDisplay")?.as_deref() {
        None | Some("short") => " compact-short",
        Some("long") => " compact-long",
        _ => return Err("Invalid compactDisplay.".into()),
    };
    if compact {
        spec.push_str(compact_width);
    }
    let grouping = option(c, opts, "useGrouping")?;
    let default_group = if compact { " group-min2" } else { "" };
    spec.push_str(match grouping {
        UNDEF => default_group,
        redjs::webapi::util::TRUE => " group-on-aligned",
        v if !c.truthy(v) => " group-off",
        v => match String::from_utf16_lossy(&c.primitive_units(v)?).as_str() {
            "auto" => " group-auto",
            "always" => " group-on-aligned",
            "min2" => " group-min2",
            "true" | "false" => default_group,
            _ => return Err("Invalid useGrouping.".into()),
        },
    });
    spec.push_str(
        match (text(c, opts, "signDisplay")?.as_deref(), accounting) {
            (None | Some("auto"), false) => "",
            (None | Some("auto"), true) => " sign-accounting",
            (Some("always"), false) => " sign-always",
            (Some("always"), true) => " sign-accounting-always",
            (Some("never"), _) => " sign-never",
            (Some("exceptZero"), false) => " sign-except-zero",
            (Some("exceptZero"), true) => " sign-accounting-except-zero",
            (Some("negative"), false) => " sign-negative",
            (Some("negative"), true) => " sign-accounting-negative",
            _ => return Err("Invalid signDisplay.".into()),
        },
    );
    let spec = spec.encode_utf16().collect::<Vec<_>>();
    let mut status = 0;
    // SAFETY: the UTF-16 skeleton and terminated locale stay live until the call returns.
    unsafe {
        owned(
            formatter_open(spec.as_ptr(), spec.len() as i32, loc.as_ptr(), &mut status),
            status,
            formatter_close,
        )
    }
}

pub(super) fn render(fmt: &super::Owned, decimal: &str) -> Result<String, String> {
    let mut status = 0;
    // SAFETY: the formatter and result stay live through the final output read.
    let units = unsafe {
        let result = owned(result_open(&mut status), status, result_close)?;
        format_decimal(
            fmt.0,
            decimal.as_ptr().cast(),
            decimal.len() as i32,
            result.0,
            &mut status,
        );
        check(status)?;
        output(|out, size, status| result_string(result.0, out, size, status))?
    };
    Ok(String::from_utf16_lossy(&units))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::tests::fixture;

    #[test]
    fn currency_precision_comes_from_icu() {
        redjs::icu::initialize().unwrap();
        assert_eq!(currency_precision("JPY").unwrap(), 0);
        assert_eq!(currency_precision("USD").unwrap(), 2);
        assert_eq!(currency_precision("KWD").unwrap(), 3);
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn units_currency_and_special_values() {
        fixture(
            r#"() {
            return [
                (1234).toLocaleString("en",{style:"unit",unit:"kilometer-per-hour",unitDisplay:"narrow",useGrouping:true}),
                (1.2).toLocaleString("en",{style:"currency",currency:"jpy",currencyDisplay:"code",maximumFractionDigits:2}),
                (13).toLocaleString("en",{style:"currency",currency:"KWD",currencyDisplay:"code",signDisplay:"always",currencySign:"accounting"}),
                (1234).toLocaleString("en",{notation:"compact"}),
                (Infinity).toLocaleString("en"),
                (NaN).toLocaleString("en"),
                (1234.5).toLocaleString("en",{style:"currency",currency:"USD",notation:"scientific"})
            ].join("|");
        }"#,
            |m, f| {
                // SAFETY: this fixture takes no arguments and returns a string.
                let value = unsafe { m.call(f, &[]) }.unwrap();
                let result = m.text(&value).unwrap();
                let fields: Vec<_> = result.split('|').collect();
                assert!(fields[0].contains("1,234"), "{result}");
                assert!(
                    fields[1].contains("JPY")
                        && fields[1].contains("1.2")
                        && !fields[1].contains("1.20"),
                    "{result}"
                );
                assert!(
                    fields[2].contains("KWD")
                        && fields[2].contains("13.000")
                        && fields[2].contains('+'),
                    "{result}"
                );
                assert_eq!(fields[4], "∞");
                assert_eq!(fields[5], "NaN");
                assert!(fields[6].contains("1.235"), "{result}");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn number_formatting_honors_precision_and_numbering_system() {
        fixture(
            r#"() {
            return [
                (12.125).toLocaleString("en",{maximumFractionDigits:2,roundingMode:"halfEven"}),
                (11.99).toLocaleString("en",{maximumFractionDigits:0,roundingMode:"floor",signDisplay:"always"}),
                (1.24).toLocaleString("en",{minimumFractionDigits:2,maximumFractionDigits:2,roundingIncrement:5}),
                (10).toLocaleString("en",{minimumFractionDigits:2,trailingZeroDisplay:"stripIfInteger"}),
                (0.25).toLocaleString("en",{style:"percent"}),
                (1234).toLocaleString("en",{useGrouping:"min2"}),
                (123).toLocaleString("en",{numberingSystem:"arab"}),
                (12.345).toLocaleString("en",{maximumSignificantDigits:2,maximumFractionDigits:2,roundingPriority:"lessPrecision"}),
                (9).toLocaleString("en",{minimumIntegerDigits:3}),
                (123).toLocaleString("en-u-nu-arab",{numberingSystem:"foobar"}),
                (123).toLocaleString("en-u-nu-arab",{numberingSystem:"roman"}),
            ].join("|");
        }"#,
            |m, f| {
                // SAFETY: the closed fixture formats numeric literals only.
                let value = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(
                    m.text(&value).unwrap(),
                    "12.12|+11|1.25|10|25%|1234|١٢٣|12|009|١٢٣|١٢٣"
                );
            },
        );
    }
}
