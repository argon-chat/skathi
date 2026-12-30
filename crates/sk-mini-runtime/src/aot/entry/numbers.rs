use super::{
    operations::calls, Calls, Instance, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT,
};
use crate::aot::abi::js;
use crate::aot::abi::op;
use num_bigint::BigUint;
use num_traits::ToPrimitive;
use redjs::webapi::util::{dec_f64, enc_bool, enc_f64, FALSE, NULL, TRUE, UNDEF};
use std::cmp::Ordering;

impl Instance<'_> {
    pub(super) fn bind_numbers(&mut self) -> Result<(), String> {
        for (id, name) in [
            (js::IS_FINITE, "isFinite"),
            (js::IS_NA_N, "isNaN"),
            (js::PARSE_FLOAT, "parseFloat"),
            (js::PARSE_INT, "parseInt"),
        ] {
            let function = self.native_function(false, crate::engine::U)?;
            let key = self.layout.intern(&self.image, name)?;
            self.globals.set(&mut self.vm, key, function.bits)?;
            self.bindings.dispatch.insert(function.bits, id);
            self.bindings.intrinsics.insert(id, function);
        }
        Ok(())
    }
}

struct Number;
#[skathi_macros::aot_class(Number)]
impl Number {
    #[call]
    fn convert(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        intrinsic(c, js::NUMBER, args)
    }

    #[constructor]
    fn construct(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let value = Self::convert(c, args)?;
        super::boxed::object(c, value)
    }

    #[static_method(isFinite, isInteger, isNaN, isSafeInteger)]
    fn check(_: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        let first = args.first().copied().unwrap_or(UNDEF);
        Ok(enc_bool(dec_f64(first).is_some_and(|n| match id {
            js::NUMBER_IS_FINITE => n.is_finite(),
            js::NUMBER_IS_INTEGER => n.fract() == 0.,
            js::NUMBER_IS_NA_N => n.is_nan(),
            _ => n.fract() == 0. && n.abs() <= 9007199254740991.,
        })))
    }

    #[dispatch]
    fn invoke(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        method(c, id, super::boxed::primitive(c, receiver), args)
    }
}

pub(super) fn space(ch: char) -> bool {
    ch == '\u{feff}' || ch != '\u{85}' && ch.is_whitespace()
}

fn decimal_prefix(text: &str) -> Option<&str> {
    let b = text.as_bytes();
    let sign = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    if text[sign..].starts_with("Infinity") {
        return Some(&text[..sign + "Infinity".len()]);
    }
    let digits =
        |start: usize| start + b[start..].iter().take_while(|d| d.is_ascii_digit()).count();
    let mut i = digits(sign);
    let integer = i > sign;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let end = digits(i);
        if !integer && end == i {
            return None;
        }
        i = end;
    } else if !integer {
        return None;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let start = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        let end = digits(start);
        if end > start {
            i = end;
        }
    }
    Some(&text[..i])
}

fn decimal(text: &str, full: bool) -> f64 {
    decimal_prefix(text)
        .filter(|s| !full || s.len() == text.len())
        .and_then(|s| s.parse().ok())
        .unwrap_or(f64::NAN)
}

fn digits(text: &str, base: u32, full: bool) -> f64 {
    let end = text
        .as_bytes()
        .iter()
        .take_while(|&&ch| char::from(ch).is_digit(base))
        .count();
    if end == 0 || full && end != text.len() {
        return f64::NAN;
    }
    let text = &text[..end];
    if base == 10 {
        return text.parse().unwrap_or(f64::NAN);
    }
    let digits = text.chars().map(|ch| f64::from(ch.to_digit(base).unwrap()));
    let radix = f64::from(base);
    let n = digits.clone().fold(0., |n, d| n * radix + d);
    if !base.is_power_of_two() || n < (1u64 << 53) as f64 {
        return n;
    }
    // WebKit counts from the low end when a power-of-two radix overflows the mantissa.
    let mut weight = 1.;
    let mut rounded = 0.;
    for digit in digits.rev() {
        if digit != 0. {
            rounded += digit * weight;
        }
        weight *= radix;
    }
    rounded
}

fn parse_int(text: &str, radix: i32) -> f64 {
    let text = text.trim_start_matches(space);
    let negative = text.starts_with('-');
    let mut text = text.strip_prefix(['+', '-']).unwrap_or(text);
    let prefix = matches!(radix, 0 | 16) && matches!(text.as_bytes(), [b'0', b'x' | b'X', ..]);
    let base = if prefix {
        text = &text[2..];
        16
    } else if radix == 0 {
        10
    } else if (2..=36).contains(&radix) {
        radix as u32
    } else {
        return f64::NAN;
    };
    let value = digits(text, base, false);
    if negative && !value.is_nan() {
        -value
    } else {
        value
    }
}

fn radix_prefix(text: &str) -> Option<u32> {
    match text.as_bytes() {
        [b'0', b'x' | b'X', ..] => Some(16),
        [b'0', b'o' | b'O', ..] => Some(8),
        [b'0', b'b' | b'B', ..] => Some(2),
        _ => None,
    }
}

pub(crate) fn parse_number(text: &str) -> f64 {
    let text = text.trim_matches(space);
    if text.is_empty() {
        0.
    } else if let Some(radix) = radix_prefix(text) {
        digits(&text[2..], radix, true)
    } else {
        decimal(text, true)
    }
}

pub(super) fn number(c: &Calls<'_>, bits: u64) -> Result<f64, String> {
    match bits {
        FALSE | NULL => Ok(0.),
        TRUE => Ok(1.),
        UNDEF => Ok(f64::NAN),
        _ if let Some(n) = dec_f64(bits) => Ok(n),
        _ if let Some(NativeCell::String(s)) = c.vm.native_cell(bits) => {
            Ok(parse_number(&s.to_string_lossy()))
        }
        _ => Err("Number conversion requires a primitive in mini.".into()),
    }
}

pub(super) fn intrinsic(c: &mut Calls<'_>, id: u32, args: &[u64]) -> Result<u64, String> {
    let value = args.first().copied().unwrap_or(UNDEF);
    if matches!(id, js::IS_FINITE | js::IS_NA_N) {
        let n = coerce(c, value)?;
        return Ok(enc_bool(if id == js::IS_FINITE {
            n.is_finite()
        } else {
            n.is_nan()
        }));
    }
    if id == js::NUMBER {
        if args.is_empty() {
            return Ok(enc_f64(0.));
        }
        let value = primitive(c, value, "number")?;
        if let Some(n) = super::bigint::get(c, value) {
            return Ok(enc_f64(
                n.to_f64().ok_or("Cannot convert BigInt to Number.")?,
            ));
        }
        return Ok(enc_f64(number(c, value)?));
    }
    let value = primitive(c, value, "string")?;
    let text = String::from_utf16_lossy(&c.primitive_units(value)?);
    let parsed = match id {
        js::PARSE_FLOAT => decimal(text.trim_start_matches(space), false),
        js::PARSE_INT => {
            let radix = coerce(c, args.get(1).copied().unwrap_or(UNDEF))?;
            parse_int(&text, int32(radix) as i32)
        }
        _ => return Err("Unknown AOT number method.".into()),
    };
    Ok(enc_f64(parsed))
}

type Ptr = *const *const RuntimeTable;

pub(super) fn intl_number(n: f64) -> String {
    if n == 0. && n.is_sign_negative() {
        return "-0".into();
    }
    // The JSON formatter selects the even shortest decimal when two are equally close.
    match serde_json::Number::from_f64(n) {
        Some(value) => value.to_string(),
        None => decimal_string(n),
    }
}

pub(super) fn intl_string(text: &str) -> String {
    let text = text.trim_matches(space);
    if text.is_empty() {
        return "0".into();
    }
    if let Some(radix) = radix_prefix(text) {
        let value = digits(&text[2..], radix, true);
        if !value.is_finite() {
            return intl_number(value);
        }
        return BigUint::parse_bytes(&text.as_bytes()[2..], radix)
            .unwrap()
            .to_string();
    }
    if decimal_prefix(text) != Some(text) {
        return "NaN".into();
    }
    // Only overflow and underflow use the rounded value. ICU receives the original digits.
    if text.len() > f64::MAX_10_EXP as usize || text.contains(['e', 'E']) {
        let n = text.parse::<f64>().unwrap_or(f64::NAN);
        if n == 0. || !n.is_finite() {
            return intl_number(n);
        }
    }
    text.strip_prefix('+').unwrap_or(text).to_owned()
}

fn decimal_string(n: f64) -> String {
    if n == 0. {
        return "0".into();
    }
    if n.is_infinite() {
        return if n < 0. { "-Infinity" } else { "Infinity" }.into();
    }
    if n.abs() >= 1e21 {
        return format!("{n:e}").replace('e', "e+");
    }
    if n.abs() < 1e-6 {
        return format!("{n:e}");
    }
    n.to_string()
}

fn significant(n: f64, requested: Option<i32>, exponential: bool) -> Result<String, String> {
    if !n.is_finite() || requested.is_none() && !exponential {
        return Ok(decimal_string(n));
    }
    let mut result = if n < 0. {
        String::from("-")
    } else {
        String::new()
    };
    let (mut digits, mut exponent) = if let Some(p) = requested {
        let width = if exponential {
            if !(0..=100).contains(&p) {
                return Err("Number.toExponential requires 0 to 100 fraction digits.".into());
            }
            p as usize + 1
        } else {
            if !(1..=100).contains(&p) {
                return Err("Number.toPrecision requires 1 to 100 significant digits.".into());
            }
            p as usize
        };
        // Convert the exact binary value to an integer times 10^-scale before rounding ties up.
        let bits = n.abs().to_bits();
        let e = (bits >> 52) as i32;
        let mantissa = bits & ((1 << 52) - 1) | (u64::from(e != 0) << 52);
        let power = e.max(1) - 1075;
        let mut coefficient = BigUint::from(mantissa);
        let scale = if power < 0 && n != 0. {
            coefficient *= BigUint::from(5u8).pow((-power) as u32);
            -power
        } else {
            coefficient <<= power.max(0) as usize;
            0
        };
        let mut digits = coefficient.to_string().into_bytes();
        let mut exponent = digits.len() as i32 - scale - 1;
        let carry = digits.get(width).is_some_and(|&d| d >= b'5');
        digits.resize(width, b'0');
        if carry {
            if let Some(index) = digits.iter().rposition(|&d| d < b'9') {
                digits[index] += 1;
                digits[index + 1..].fill(b'0');
            } else {
                digits.fill(b'0');
                digits[0] = b'1';
                exponent += 1;
            }
        }
        (String::from_utf8(digits).unwrap(), exponent)
    } else {
        let shortest = format!("{:e}", n.abs());
        let (digits, exp) = shortest.split_once('e').unwrap();
        (digits.replace('.', ""), exp.parse().unwrap())
    };
    if exponential || exponent < -6 || exponent >= digits.len() as i32 {
        if digits.len() > 1 {
            digits.insert(1, '.');
        }
        result.push_str(&digits);
        result.push_str(&format!("e{exponent:+}"));
    } else if exponent < 0 {
        result.push_str("0.");
        result.extend(std::iter::repeat_n('0', (-exponent - 1) as usize));
        result.push_str(&digits);
    } else {
        exponent += 1;
        if (exponent as usize) < digits.len() {
            digits.insert(exponent as usize, '.');
        }
        result.push_str(&digits);
    }
    Ok(result)
}

fn fixed(n: f64, places: i32) -> Result<String, String> {
    if !(0..=100).contains(&places) {
        return Err("Number.toFixed requires 0 to 100 fraction digits.".into());
    }
    if !n.is_finite() || n.abs() >= 1e21 {
        return Ok(decimal_string(n));
    }
    let n = if n == 0. { 0. } else { n };
    let mut result = format!("{:.*}", places as usize, n);
    // Rust rounds ties to even. For an exact half rounded down, ECMAScript
    // needs the other neighbour. Removing powers of two leaves an odd factor;
    // multiplying by 5^places does not change it modulo four.
    let bits = n.abs().to_bits();
    let significand = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
    let shift = significand.trailing_zeros();
    let exponent = (bits >> 52) as i32 - 1075 + shift as i32;
    if exponent + places == -1 && (significand >> shift) & 3 == 1 {
        let last = result.pop().unwrap();
        result.push((last as u8 + 1) as char);
    }
    Ok(result)
}

// 1088 fractional bits retain even half the smallest subnormal spacing.
type Fraction = [u64; 17];

fn fraction(n: f64, half: bool) -> Fraction {
    let b = n.to_bits();
    let e = (b >> 52) as usize;
    let mantissa = (b & ((1u64 << 52) - 1)) | (u64::from(e != 0) << 52);
    let shift = 1088 - 1075 + e.max(1) - usize::from(half);
    let word = 16 - shift / 64;
    let mut result = [0; 17];
    result[word] = mantissa << (shift % 64);
    if word > 0 && !shift.is_multiple_of(64) {
        result[word - 1] = mantissa >> (64 - shift % 64);
    }
    result
}

fn scale(f: &mut Fraction, base: u32) -> u32 {
    let mut carry = 0;
    for limb in f.iter_mut().rev() {
        let n = u128::from(*limb) * u128::from(base) + carry;
        *limb = n as u64;
        carry = n >> 64;
    }
    carry as u32
}

fn fraction_digits(n: f64, base: u32) -> Vec<u32> {
    let mut rest = fraction(n.fract(), false);
    let mut lower = fraction(n - n.next_down(), true);
    let mut upper = fraction(n.next_up() - n, true);
    let mut odd = n as u64 & 1 != 0;
    let mut digits = Vec::new();
    loop {
        let digit = scale(&mut rest, base);
        digits.push(digit);
        odd = ((odd as u32) * base + digit) & 1 != 0;
        for bound in [&mut lower, &mut upper] {
            if scale(bound, base) != 0 {
                bound.fill(u64::MAX);
            }
        }
        let mut half = [0; 17];
        half[0] = 1 << 63;
        if rest > half || rest == half && odd {
            let mut gap = rest.map(|x| !x);
            for limb in gap.iter_mut().rev() {
                *limb = limb.wrapping_add(1);
                if *limb != 0 {
                    break;
                }
            }
            if gap < upper {
                while digits.last() == Some(&(base - 1)) {
                    digits.pop();
                }
                *digits.last_mut().unwrap() += 1;
                break;
            }
        } else if rest < lower {
            while digits.last() == Some(&0) {
                digits.pop();
            }
            break;
        }
    }
    digits
}

pub(super) fn radix_string(n: f64, radix: i32) -> Result<String, String> {
    if !(2..=36).contains(&radix) {
        return Err("Number.toString requires a radix from 2 to 36.".into());
    }
    if radix == 10 || n == 0. || !n.is_finite() {
        return Ok(decimal_string(n));
    }
    let base = radix as u32;
    let abs = n.abs();
    let exponent = ((abs.to_bits() >> 52) as i32 - 1075).max(0);
    let mut whole = if exponent == 0 {
        abs as u64
    } else {
        (abs.to_bits() & ((1u64 << 52) - 1)) | (1u64 << 52)
    };
    let mut digits = Vec::new();
    loop {
        digits.push((whole % u64::from(base)) as u32);
        whole /= u64::from(base);
        if whole == 0 {
            break;
        }
    }
    for _ in 0..exponent {
        let mut carry = 0;
        for digit in &mut digits {
            let d = *digit * 2 + carry;
            *digit = d % base;
            carry = d / base;
        }
        if carry != 0 {
            digits.push(carry);
        }
    }
    let mut result = String::new();
    if n < 0. {
        result.push('-');
    }
    let render = |d| char::from_digit(d, base).unwrap();
    result.extend(digits.into_iter().rev().map(render));
    if abs.fract() != 0. {
        result.push('.');
        result.extend(fraction_digits(abs, base).into_iter().map(render));
    }
    Ok(result)
}

fn string(c: &mut Calls<'_>, value: String) -> Result<u64, String> {
    Ok(c.vm.alloc_native(NativeCell::string(&value))?.bits)
}

pub(super) fn method(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
    args: &[u64],
) -> Result<u64, String> {
    let n = if receiver == c.bindings.intrinsics[&js::NUMBER_PROTOTYPE].bits {
        0.
    } else {
        dec_f64(receiver).ok_or("Number method requires a numeric receiver.")?
    };
    if id == js::NUMBER_PROTO_VALUE_OF {
        return Ok(enc_f64(n));
    }
    let arg = args.first().copied().unwrap_or(UNDEF);
    let value = match id {
        js::NUMBER_PROTO_TO_EXPONENTIAL | js::NUMBER_PROTO_TO_PRECISION => significant(
            n,
            if arg == UNDEF {
                None
            } else {
                Some(coerce(c, arg)? as i32)
            },
            id == js::NUMBER_PROTO_TO_EXPONENTIAL,
        )?,
        js::NUMBER_PROTO_TO_FIXED => fixed(n, coerce(c, arg)? as i32)?,
        js::NUMBER_PROTO_TO_LOCALE_STRING => super::locale::number(c, &intl_number(n), args)?,
        js::NUMBER_PROTO_TO_STRING => radix_string(
            n,
            if arg == UNDEF {
                10
            } else {
                coerce(c, arg)? as i32
            },
        )?,
        _ => return Err("Unknown AOT Number method.".into()),
    };
    string(c, value)
}

#[skathi_macros::aot_fn]
unsafe fn radix_number(instance: Ptr, n: f64, radix: i32) -> u64 {
    // SAFETY: the stub keeps the allocating instance live through the call.
    let c = unsafe { calls(instance) };
    radix_string(n, radix)
        .and_then(|s| string(c, s))
        .unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn radix_i32(instance: Ptr, n: i32, radix: i32) -> u64 {
    // SAFETY: the integer variant has the same instance and result.
    unsafe { radix_number(instance, n.into(), radix) }
}

#[skathi_macros::aot_fn]
pub(super) fn int32(n: f64) -> usize {
    ((n.trunc() % 4294967296.) as i64 as u32) as usize
}

#[skathi_macros::aot_fn]
unsafe fn to_number(instance: Ptr, value: u64) -> f64 {
    // SAFETY: the stub keeps its primitive operand and its instance live.
    let c = unsafe { calls(instance) };
    coerce(c, value).unwrap_or_else(|e| {
        c.fail(e);
        f64::NAN
    })
}

#[skathi_macros::aot_fn]
unsafe fn boxed(instance: Ptr, value: u64) -> OperationResult {
    // SAFETY: NumberOfAnyValue receives a rooted argument to the Number constructor.
    let c = unsafe { calls(instance) };
    let value = intrinsic(c, js::NUMBER, &[value]).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe fn units<T: Copy + Into<u16>>(ptr: *const T, len: u32) -> String {
    if len == 0 {
        return String::new();
    }
    // SAFETY: the leaf stub holds a flat Latin-1 or UTF-16 range of the requested length.
    let input = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    char::decode_utf16(input.iter().copied().map(Into::into))
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

#[skathi_macros::aot_fn]
unsafe fn parse<T: Copy + Into<u16>>(ptr: *const T, len: u32, radix: i32) -> f64 {
    // SAFETY: the operation specifies the element width of the borrowed range.
    parse_int(&unsafe { units(ptr, len) }, radix)
}

#[skathi_macros::aot_fn]
unsafe fn convert<T: Copy + Into<u16>>(ptr: *const T, len: u32) -> f64 {
    // SAFETY: the operation specifies the element width of the borrowed range.
    parse_number(&unsafe { units(ptr, len) })
}

#[skathi_macros::aot_fn]
fn parse_numeric(n: f64) -> f64 {
    if n == 0. {
        return 0.;
    }
    if !n.is_finite() {
        return f64::NAN;
    }
    if (1e-6..1e21).contains(&n.abs()) {
        return n.trunc();
    }
    parse_int(&format!("{n:e}"), 10)
}

pub(super) fn coerce(c: &mut Calls<'_>, value: u64) -> Result<f64, String> {
    let value = primitive(c, value, "number")?;
    number(c, value)
}

pub(super) fn primitive(c: &mut Calls<'_>, value: u64, hint: &str) -> Result<u64, String> {
    if matches!(
        c.vm.native_cell(value),
        None | Some(NativeCell::String(_) | NativeCell::Symbol(_) | NativeCell::BigInt(_))
    ) {
        return Ok(value);
    }
    let symbol = c.bindings.intrinsics[&js::SYMBOL_TO_PRIMITIVE].bits;
    let key = super::descriptors::property_key(c, symbol)?;
    if let Some(method) = super::objects::get(c, value, key)?
        && !matches!(method, NULL | UNDEF)
    {
        let hint = c.vm.alloc_native(NativeCell::string(hint))?;
        let result = c.host_call(method, value, &[hint.bits])?;
        if matches!(
            c.vm.native_cell(result),
            None | Some(NativeCell::String(_) | NativeCell::Symbol(_) | NativeCell::BigInt(_))
        ) {
            return Ok(result);
        }
        return Err("Symbol.toPrimitive must return a primitive.".into());
    }
    ordinary_primitive(c, value, hint)
}

pub(super) fn ordinary_primitive(c: &mut Calls<'_>, value: u64, hint: &str) -> Result<u64, String> {
    let order = if hint == "string" {
        ["toString", "valueOf"]
    } else {
        ["valueOf", "toString"]
    };
    for name in order {
        let key = c.layout.intern(&c.image, name)?;
        if let Some(method) = super::objects::get(c, value, key)?
            && c.callable(method)
        {
            let result = c.host_call(method, value, &[])?;
            if matches!(
                c.vm.native_cell(result),
                None | Some(NativeCell::String(_) | NativeCell::Symbol(_) | NativeCell::BigInt(_))
            ) {
                return Ok(result);
            }
        }
    }
    Err("Cannot convert this AOT operand to a primitive.".into())
}

fn binary(c: &mut Calls<'_>, op: usize, a: u64, b: u64) -> Result<u64, String> {
    let hint = if op == op::VALUE_ADD {
        "default"
    } else {
        "number"
    };
    let a = primitive(c, a, hint)?;
    let b = primitive(c, b, hint)?;
    if op == op::VALUE_ADD
        && [a, b]
            .iter()
            .any(|&v| matches!(c.vm.native_cell(v), Some(NativeCell::String(_))))
    {
        let mut units = c.primitive_units(a)?;
        units.extend(c.primitive_units(b)?);
        let s =
            crate::aot::string::FlatString::from_utf16(super::Header::string(), units.into_iter());
        return Ok(c.vm.alloc_native(NativeCell::String(s))?.bits);
    }
    match (super::bigint::get(c, a), super::bigint::get(c, b)) {
        (Some(a), Some(b)) => return super::bigint::binary(c, op, a, b),
        (None, None) => {}
        _ => {
            return Err(
                "Cannot mix BigInt and Number. Convert both operands to the same numeric type."
                    .into(),
            );
        }
    }
    let (a, b) = (number(c, a)?, number(c, b)?);
    Ok(enc_f64(match op {
        op::VALUE_ADD => a + b,
        op::VALUE_SUB => a - b,
        op::VALUE_MUL => a * b,
        op::VALUE_DIV => a / b,
        op::VALUE_MOD => a % b,
        op::VALUE_POW => crate::aot::table::pow(a, b),
        op::VALUE_BIT_AND => f64::from((int32(a) & int32(b)) as i32),
        op::VALUE_BIT_OR => f64::from((int32(a) | int32(b)) as i32),
        op::VALUE_BIT_XOR => f64::from((int32(a) ^ int32(b)) as i32),
        op::VALUE_L_SHIFT => f64::from((int32(a) as i32).wrapping_shl(int32(b) as u32)),
        op::VALUE_R_SHIFT => f64::from((int32(a) as i32).wrapping_shr(int32(b) as u32)),
        op::VALUE_UR_SHIFT => f64::from((int32(a) as u32).wrapping_shr(int32(b) as u32)),
        _ => unreachable!(),
    }))
}

#[skathi_macros::aot_fn]
unsafe fn arithmetic<const OP: usize>(p: Ptr, a: u64, b: u64) -> OperationResult {
    // SAFETY: the stub keeps both operands alive through JS conversions.
    let c = unsafe { calls(p) };
    let value = binary(c, OP, a, b).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

fn unary(c: &mut Calls<'_>, op: usize, arg: u64) -> Result<u64, String> {
    let value = primitive(c, arg, "number")?;
    if let Some(n) = super::bigint::get(c, value) {
        if op == op::TO_NUMERIC {
            return Ok(value);
        }
        return super::bigint::unary(c, op, n);
    }
    let n = number(c, value)?;
    Ok(super::Value::number(match op {
        op::VALUE_NEGATE => -n,
        op::VALUE_BIT_NOT => f64::from(!(int32(n) as i32)),
        op::TO_NUMERIC => n,
        op::INCREMENT => n + 1.,
        op::DECREMENT => n - 1.,
        _ => unreachable!(),
    })
    .bits)
}

#[skathi_macros::aot_fn]
unsafe fn unary_operation<const OP: usize>(p: Ptr, arg: u64) -> OperationResult {
    // SAFETY: the current frame roots the converted operand.
    let c = unsafe { calls(p) };
    let value = unary(c, OP, arg).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn is_object(c: &Calls<'_>, v: u64) -> bool {
    !matches!(
        c.vm.native_cell(v),
        None | Some(NativeCell::String(_) | NativeCell::Symbol(_) | NativeCell::BigInt(_))
    )
}

fn compare(c: &mut Calls<'_>, op: usize, a: u64, b: u64) -> Result<bool, String> {
    let equality = op == op::COMPARE_EQ;
    if equality {
        if matches!(a, NULL | UNDEF) || matches!(b, NULL | UNDEF) {
            return Ok(matches!(a, NULL | UNDEF) && matches!(b, NULL | UNDEF));
        }
        if is_object(c, a) && is_object(c, b) {
            return Ok(a == b);
        }
    }
    let hint = if equality { "default" } else { "number" };
    let a = primitive(c, a, hint)?;
    let b = primitive(c, b, hint)?;
    if equality
        && (matches!(a, NULL | UNDEF)
            || matches!(b, NULL | UNDEF)
            || matches!(c.vm.native_cell(a), Some(NativeCell::Symbol(_)))
            || matches!(c.vm.native_cell(b), Some(NativeCell::Symbol(_))))
    {
        return Ok(a == b);
    }
    if matches!(c.vm.native_cell(a), Some(NativeCell::Symbol(_)))
        || matches!(c.vm.native_cell(b), Some(NativeCell::Symbol(_)))
    {
        return Err("Cannot convert a Symbol value to a number.".into());
    }
    let order = if let (Some(NativeCell::String(a)), Some(NativeCell::String(b))) =
        (c.vm.native_cell(a), c.vm.native_cell(b))
    {
        let a = (0..a.len() as usize).map(|i| a.unit(i));
        let b = (0..b.len() as usize).map(|i| b.unit(i));
        Some(a.cmp(b))
    } else if let Some(n) = super::bigint::get(c, a) {
        super::bigint::compare(c, &n, b)
    } else if let Some(n) = super::bigint::get(c, b) {
        super::bigint::compare(c, &n, a).map(Ordering::reverse)
    } else {
        number(c, a)?.partial_cmp(&number(c, b)?)
    };
    Ok(order.is_some_and(|ordering| match op {
        op::COMPARE_LESS => ordering.is_lt(),
        op::COMPARE_LESS_EQ => ordering.is_le(),
        op::COMPARE_GREATER => ordering.is_gt(),
        op::COMPARE_GREATER_EQ => ordering.is_ge(),
        _ => ordering.is_eq(),
    }))
}

#[skathi_macros::aot_fn]
unsafe fn comparison<const OP: usize>(p: Ptr, a: u64, b: u64) -> OperationResult {
    // SAFETY: the active frame roots both operands until conversions finish.
    let c = unsafe { calls(p) };
    let value = compare(c, OP, a, b)
        .map(u64::from)
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
fn checked_sum(word: i64, addend: i64) -> i64 {
    // A checked sum is biased by 2^52, with overflowing integers carried as doubles.
    const BIAS: i64 = 1 << 52;
    let carried = word.wrapping_sub(BIAS);
    let number = if (0..=2 * BIAS).contains(&word) {
        carried as f64
    } else {
        f64::from_bits(carried as u64)
    };
    let sum = number + addend as f64;
    if sum.abs() <= BIAS as f64 {
        sum as i64 + BIAS
    } else {
        (sum.to_bits() as i64).wrapping_add(BIAS)
    }
}

const MAX_TRACKED: i64 = (1 << 62) - 1;

#[skathi_macros::aot_fn]
fn try_integer(value: u64) -> i64 {
    dec_f64(value)
        .filter(|n| n.abs() <= MAX_TRACKED as f64 && n.fract() == 0.)
        .map_or(i64::MIN, |n| n as i64)
}

#[skathi_macros::aot_fn]
fn round_bound(n: f64, flags: u32) -> i64 {
    if n.is_nan() {
        if flags & 2 != 0 {
            MAX_TRACKED
        } else {
            -MAX_TRACKED
        }
    } else {
        let rounded = if flags & 1 != 0 { n.ceil() } else { n.floor() };
        (rounded as i64).clamp(-MAX_TRACKED, MAX_TRACKED)
    }
}

#[skathi_macros::aot_fn]
unsafe fn mixed<const OP: usize>(p: Ptr, value: u64, flags: u32, n: f64) -> f64 {
    // SAFETY: the active frame supplies one rooted operand and one unboxed double.
    let c = unsafe { calls(p) };
    let other = coerce(c, value).unwrap_or_else(|e| {
        c.fail(e);
        f64::NAN
    });
    let (a, b) = if flags >> 31 == 0 {
        (n, other)
    } else {
        (other, n)
    };
    match OP {
        op::ADD_NUMBER_AND_VALUE_AS_NUMBER => a + b,
        op::SUB_NUMBER_AND_VALUE_AS_NUMBER => a - b,
        op::MUL_NUMBER_AND_VALUE_AS_NUMBER => a * b,
        _ => a / b,
    }
}

#[skathi_macros::aot_fn]
unsafe fn to_length(p: Ptr, value: u64) -> OperationResult {
    // SAFETY: the stub holds the operand across any user-defined conversion.
    let c = unsafe { calls(p) };
    let value = coerce(c, value)
        .map(|n| {
            enc_f64(if n > 0. {
                n.trunc().min(9_007_199_254_740_991.)
            } else {
                0.
            })
        })
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::TO_LENGTH] = to_length as *const ();
    super::math::install(slots);
    super::bigint::install(slots);
    super::boxed::install(slots);
    slots[op::VALUE_ADD] = arithmetic::<{ op::VALUE_ADD }> as *const ();
    slots[op::VALUE_SUB] = arithmetic::<{ op::VALUE_SUB }> as *const ();
    slots[op::VALUE_MUL] = arithmetic::<{ op::VALUE_MUL }> as *const ();
    slots[op::VALUE_DIV] = arithmetic::<{ op::VALUE_DIV }> as *const ();
    slots[op::VALUE_MOD] = arithmetic::<{ op::VALUE_MOD }> as *const ();
    slots[op::VALUE_POW] = arithmetic::<{ op::VALUE_POW }> as *const ();
    slots[op::VALUE_BIT_AND] = arithmetic::<{ op::VALUE_BIT_AND }> as *const ();
    slots[op::VALUE_BIT_OR] = arithmetic::<{ op::VALUE_BIT_OR }> as *const ();
    slots[op::VALUE_BIT_XOR] = arithmetic::<{ op::VALUE_BIT_XOR }> as *const ();
    slots[op::VALUE_L_SHIFT] = arithmetic::<{ op::VALUE_L_SHIFT }> as *const ();
    slots[op::VALUE_R_SHIFT] = arithmetic::<{ op::VALUE_R_SHIFT }> as *const ();
    slots[op::VALUE_UR_SHIFT] = arithmetic::<{ op::VALUE_UR_SHIFT }> as *const ();
    slots[op::VALUE_NEGATE] = unary_operation::<{ op::VALUE_NEGATE }> as *const ();
    slots[op::VALUE_BIT_NOT] = unary_operation::<{ op::VALUE_BIT_NOT }> as *const ();
    slots[op::TO_NUMERIC] = unary_operation::<{ op::TO_NUMERIC }> as *const ();
    slots[op::INCREMENT] = unary_operation::<{ op::INCREMENT }> as *const ();
    slots[op::DECREMENT] = unary_operation::<{ op::DECREMENT }> as *const ();
    slots[op::TO_NUMBER] = to_number as *const ();
    slots[op::COMPARE_LESS] = comparison::<{ op::COMPARE_LESS }> as *const ();
    slots[op::COMPARE_LESS_EQ] = comparison::<{ op::COMPARE_LESS_EQ }> as *const ();
    slots[op::COMPARE_GREATER] = comparison::<{ op::COMPARE_GREATER }> as *const ();
    slots[op::COMPARE_GREATER_EQ] = comparison::<{ op::COMPARE_GREATER_EQ }> as *const ();
    slots[op::COMPARE_EQ] = comparison::<{ op::COMPARE_EQ }> as *const ();
    slots[op::ADD_TO_CHECKED_SUM] = checked_sum as *const ();
    slots[op::TO_INT32] = int32 as *const ();
    slots[op::TRY_CONVERT_TO_INTEGER] = try_integer as *const ();
    slots[op::ROUND_TO_INTEGER_BOUND] = round_bound as *const ();
    slots[op::ADD_NUMBER_AND_VALUE_AS_NUMBER] =
        mixed::<{ op::ADD_NUMBER_AND_VALUE_AS_NUMBER }> as *const ();
    slots[op::SUB_NUMBER_AND_VALUE_AS_NUMBER] =
        mixed::<{ op::SUB_NUMBER_AND_VALUE_AS_NUMBER }> as *const ();
    slots[op::MUL_NUMBER_AND_VALUE_AS_NUMBER] =
        mixed::<{ op::MUL_NUMBER_AND_VALUE_AS_NUMBER }> as *const ();
    slots[op::DIV_NUMBER_AND_VALUE_AS_NUMBER] =
        mixed::<{ op::DIV_NUMBER_AND_VALUE_AS_NUMBER }> as *const ();
    slots[op::NUMBER_OF_ANY_VALUE] = boxed as *const ();
    slots[op::NUMBER_TO_STRING_WITH_RADIX] = radix_number as *const ();
    slots[op::INT32_TO_STRING_WITH_RADIX] = radix_i32 as *const ();
    slots[op::PARSE_INT8] = parse::<u8> as *const ();
    slots[op::PARSE_INT_NUMBER] = parse_numeric as *const ();
    slots[op::PARSE_INT16] = parse::<u16> as *const ();
    slots[op::STRING_TO_NUMBER8] = convert::<u8> as *const ();
    slots[op::STRING_TO_NUMBER16] = convert::<u16> as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{entry::tests::fixture, Value};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn to_length_converts_objects_and_clamps_to_safe_integers() {
        fixture("(){return {valueOf(){return 4.75;}};}", |m, f| {
            // SAFETY: the fixture creates a rooted object with a local conversion method.
            let object = unsafe { m.call(f, &[]) }.unwrap();
            // SAFETY: m stays pinned through this synchronous conversion.
            unsafe { m.context() };
            crate::aot::entry::callbacks::with_frame(&mut m.vm, |c| {
                for (value, want) in [
                    (object.bits, 4.),
                    (UNDEF, 0.),
                    (enc_f64(-0.), 0.),
                    (enc_f64(f64::INFINITY), 9_007_199_254_740_991.),
                ] {
                    // SAFETY: value is immediate or rooted by object.
                    let result = unsafe { c.run_native(|p| to_length(p.cast(), value).value) }?;
                    assert_eq!(dec_f64(result), Some(want));
                }
                Ok(())
            })
            .unwrap()
        });
    }

    #[test]
    fn numeric_formatting_respects_halfway_cases_and_radices() {
        assert_eq!(significant(1.25, Some(2), false).unwrap(), "1.3");
        assert_eq!(significant(-2.5, Some(0), true).unwrap(), "-3e+0");
        assert_eq!(significant(0., Some(4), false).unwrap(), "0.000");
        assert_eq!(significant(999.99, Some(2), false).unwrap(), "1.0e+3");
        assert_eq!(
            significant(f64::from_bits(1), None, true).unwrap(),
            "5e-324"
        );
        assert_eq!(
            significant(f64::from_bits(1), Some(4), true).unwrap(),
            "4.9407e-324"
        );
        assert_eq!(significant(0.000001, Some(1), false).unwrap(), "0.000001");
        assert_eq!(significant(0.0000001, Some(1), false).unwrap(), "1e-7");
        assert_eq!(
            significant(f64::INFINITY, Some(200), true).unwrap(),
            "Infinity"
        );
        assert!(significant(0., Some(0), false).is_err());
        assert_eq!(fixed(2.5, 0).unwrap(), "3");
        assert_eq!(fixed(-1.25, 1).unwrap(), "-1.3");
        assert_eq!(fixed(2.55, 1).unwrap(), "2.5");
        assert_eq!(fixed(-0., 2).unwrap(), "0.00");
        assert_eq!(fixed(-0.001, 2).unwrap(), "-0.00");
        assert_eq!(fixed(1e21, 4).unwrap(), "1e+21");
        assert_eq!(fixed(1., 100).unwrap().len(), 102);
        assert!(fixed(0., 101).is_err());
        assert_eq!(radix_string(0.1, 16).unwrap(), "0.1999999999999a");
        assert_eq!(radix_string(-35.5, 2).unwrap(), "-100011.1");
        assert_eq!(radix_string(1295., 36).unwrap(), "zz");
        assert_eq!(radix_string(f64::from_bits(1), 2).unwrap().len(), 1076);
        assert!(radix_string(1., 1).is_err());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_number_precision_and_localization() {
        fixture(
            "(x:number) { return x.toPrecision(3) + ',' + x.toExponential(2); }",
            |m, f| {
                // SAFETY: a numeric receiver is used for both methods.
                let value = unsafe { m.call(f, &[Value::number(-1.125)]) }.unwrap();
                assert_eq!(m.text(&value).unwrap(), "-1.13,-1.13e+0");
            },
        );
        fixture(
            r#"(x:number) { return x.toLocaleString("en-US",{useGrouping:false,minimumFractionDigits:2}); }"#,
            |m, f| {
                // SAFETY: a numeric receiver and static locale options are passed to ICU.
                let value = unsafe { m.call(f, &[Value::number(1234.5)]) }.unwrap();
                assert_eq!(m.text(&value).unwrap(), "1234.50");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_number_methods_fixed_and_value_of() {
        fixture("(v:number,p:number) { return v.toFixed(p); }", |m, f| {
            for (v, places, expected) in [
                (0.125, 2., "0.13"),
                (52.375, 4., "52.3750"),
                (-0., 2., "0.00"),
            ] {
                // SAFETY: the receiver and fraction count are boxed numbers.
                let result =
                    unsafe { m.call(f, &[Value::number(v), Value::number(places)]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), expected);
            }
        });
        fixture(
            "(v:number,k:string,n:number) { return v[k](n); }",
            |m, f| {
                let key = m.string("valueOf").unwrap();
                // SAFETY: the computed key selects the Number prototype's identity method.
                let value =
                    unsafe { m.call(f, &[Value::number(-0.), key, Value::UNDEFINED]) }.unwrap();
                assert_eq!(value.as_number().unwrap().to_bits(), (-0f64).to_bits());
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_number_methods_render_radix_strings() {
        for (source, v, expected, slot) in [
            (
                r#"(v:number) { return Math.round(Math.min(255,Math.max(0,v))).toString(16).padStart(2,"0"); }"#,
                12.,
                "0c",
                496,
            ),
            ("(v:number) { return (v|0).toString(16); }", 255., "ff", 497),
        ] {
            fixture(source, |m, f| {
                assert!(m.image.uses(slot));
                // SAFETY: both entries format a small boxed integer with a fixed radix.
                let value = unsafe { m.call(f, &[Value::number(v)]) }.unwrap();
                assert_eq!(m.text(&value).unwrap(), expected);
            });
        }
    }

    #[test]
    fn numeric_grammar_distinguishes_prefix_and_whole_input() {
        assert_eq!(parse_int("\u{feff}-0XFf!", 0), -255.);
        assert_eq!(parse_int("12z", 10), 12.);
        assert_eq!(parse_int("0b101", 0), 0.);
        assert_eq!(parse_int("z", 36), 35.);
        assert!(parse_int("1", 37).is_nan());
        assert!(parse_int("0x", 16).is_nan());
        assert_eq!(parse_int("-0", 10).to_bits(), (-0f64).to_bits());
        assert_eq!(parse_numeric(-0.).to_bits(), 0);
        assert_eq!(parse_numeric(1.2e-8), 1.);
        assert_eq!(parse_numeric(-1e21), -1.);
        assert_eq!(decimal("-1.5e+px", false), -1.5);
        assert_eq!(decimal("+.5e-2px", false), 0.005);
        assert_eq!(decimal("-Infinityx", false), f64::NEG_INFINITY);
        assert_eq!(parse_number("\u{feff} \t"), 0.);
        assert_eq!(parse_number("0o10"), 8.);
        assert_eq!(parse_number("0B101"), 5.);
        assert_eq!(parse_number("0x20000000000001"), 9007199254740992.);
        for invalid in [
            "\u{85}42", "-0x10", "+0b01", "0o8", "1.e-", "inf", "0x1g", "1_000",
        ] {
            assert!(parse_number(invalid).is_nan(), "{invalid}");
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_number_parsers_accept_latin1_and_wide_input() {
        fixture(
            "(s:string) { return [parseInt(s,10),Number.parseInt(s,16),parseFloat(s),Number(s)]; }",
            |m, f| {
                assert!(m.image.uses(op::PARSE_INT8) && m.image.uses(op::PARSE_INT16));
                for input in ["12.5px", "\u{feff}12.5px"] {
                    let source = m.string(input).unwrap();
                    // SAFETY: all four calls consume the same rooted string.
                    let values = unsafe { m.call(f, &[source]) }.unwrap();
                    let Some(NativeCell::Array(a)) = m.vm.native_cell(values.bits) else {
                        panic!("Expected numbers");
                    };
                    let results = a
                        .elements()
                        .map(|v| dec_f64(v).unwrap())
                        .collect::<Vec<_>>();
                    assert_eq!(&results[..3], &[12., 18., 12.5]);
                    assert!(results[3].is_nan());
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_number_parsers_share_global_and_constructor_aliases() {
        for source in [
            "(s:string, k:string, r:number) { return Number[k](s,r); }",
            "(s:string, k:string, r:number) { return globalThis[k](s,r); }",
        ] {
            fixture(source, |m, f| {
                for (key, input, radix, expected) in [
                    ("parseInt", "-0x1F", 0., -31.),
                    ("parseInt", "ff00ff", 16., 16711935.),
                    ("parseInt", "1110", 4294967298., 14.),
                    ("parseFloat", "-.5em", 2., -0.5),
                    ("parseFloat", "1.2e+2px", 10., 120.),
                ] {
                    let args = [
                        m.string(input).unwrap(),
                        m.string(key).unwrap(),
                        Value::number(radix),
                    ];
                    // SAFETY: the key selects one of the registered parser methods.
                    let result = unsafe { m.call(f, &args) }.unwrap();
                    assert_eq!(result.as_number(), Some(expected));
                }
            });
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn negative_zero_literal_keeps_its_sign() {
        fixture("(x:number) { return Object.is(x, -0); }", |m, f| {
            for n in [0_f64, -0_f64] {
                // SAFETY: the fixture compares a boxed numeric argument with a literal.
                let result = unsafe { m.call(f, &[Value::number(n)]) }.unwrap();
                assert_eq!(result.as_bool(), Some(n.is_sign_negative()));
            }
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_number_coercion_preserves_negative_zero() {
        fixture("(s:unknown) { return Number(s); }", |m, f| {
            for (value, expected) in [
                (Value::UNDEFINED, f64::NAN),
                (Value::NULL, 0.),
                (Value::boolean(true), 1.),
                (m.string("-0").unwrap(), -0.),
                (m.string("0x10").unwrap(), 16.),
                (m.string("1e+").unwrap(), f64::NAN),
            ] {
                // SAFETY: this fixture converts a boxed primitive through Number.
                let result = unsafe { m.call(f, &[value]) }.unwrap().as_number().unwrap();
                assert_eq!(result.to_bits(), expected.to_bits());
            }
        });
    }
}
