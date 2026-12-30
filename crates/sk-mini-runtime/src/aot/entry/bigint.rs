use super::{
    numbers, operations::calls, Calls, Header, NativeCell, RuntimeTable, Value, Vm, ENTRY_COUNT,
    UNDEF,
};
use crate::aot::abi::{js, op, ty};
use crate::aot::{cell::Words, word, Image};
use num_bigint::{BigInt, Sign};
use num_traits::{FromPrimitive, ToPrimitive, Zero};
use redjs::webapi::util::{dec_f64, FALSE, TRUE};
use std::arch::naked_asm;
use std::cmp::Ordering;

const MAX_BITS: u64 = 1 << 30;
const TOO_LARGE: &str = "The result exceeds the maximum BigInt size.";
const SIGN: u64 = 1 << 55;
pub(super) const PROTO: u32 = js::BIG_INT_PROTOTYPE;

fn allocate(vm: &mut Vm, n: BigInt) -> Result<Value, String> {
    if n.bits() > MAX_BITS {
        return Err(TOO_LARGE.into());
    }
    let digits = n.iter_u64_digits();
    let mut words = Words::new(2 + digits.len());
    words[0] = Header::bigint(n.sign() == Sign::Minus).bits();
    // JSBigInt stores a 32-bit length followed by a zero-initialized hash and inline digits.
    words[1] = digits.len() as u64;
    for (out, digit) in words[2..].iter_mut().zip(digits) {
        *out = digit;
    }
    vm.alloc_native(NativeCell::BigInt(words))
}

pub(crate) fn is_zero(words: &[u64]) -> bool {
    words.len() == 2
}

pub(crate) fn equal(x: &[u64], y: &[u64]) -> bool {
    x[0] & SIGN == y[0] & SIGN && x[2..] == y[2..]
}

pub(crate) fn read(words: &[u64]) -> BigInt {
    let sign = if words[0] & SIGN == 0 {
        Sign::Plus
    } else {
        Sign::Minus
    };
    BigInt::new(
        sign,
        words[2..]
            .iter()
            .flat_map(|&d| [d as u32, (d >> 32) as u32])
            .collect(),
    )
}

pub(super) fn get(c: &Calls<'_>, value: u64) -> Option<BigInt> {
    get_value(c.vm, value)
}

fn get_value(vm: &Vm, value: u64) -> Option<BigInt> {
    match vm.native_cell(value) {
        Some(NativeCell::BigInt(words)) => Some(read(words)),
        _ => None,
    }
}

pub(crate) fn from_word(vm: &mut Vm, kind: u32, word: u64) -> Result<Value, String> {
    allocate(
        vm,
        if kind == 10 {
            (word as i64).into()
        } else {
            word.into()
        },
    )
}

pub(super) fn from_i64(c: &mut Calls<'_>, n: i64) -> Result<u64, String> {
    Ok(allocate(c.vm, n.into())?.bits)
}

pub(super) fn from_u64(c: &mut Calls<'_>, n: u64) -> Result<u64, String> {
    Ok(allocate(c.vm, n.into())?.bits)
}

pub(super) fn to_u64(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
    let value = numbers::primitive(c, value, "number")?;
    primitive_word(c.vm, value)
}

pub(super) fn primitive_word(vm: &Vm, value: u64) -> Result<u64, String> {
    let n = convert_primitive(vm, value, false)?;
    let low = n.iter_u64_digits().next().unwrap_or(0);
    Ok(if n.sign() == Sign::Minus {
        low.wrapping_neg()
    } else {
        low
    })
}

fn parse(s: &str) -> Option<BigInt> {
    let s = s.trim_matches(numbers::space);
    if s.is_empty() {
        return Some(BigInt::ZERO);
    }
    let (radix, digits) = match s.as_bytes() {
        [b'0', b'x' | b'X', ..] => (16, &s[2..]),
        [b'0', b'o' | b'O', ..] => (8, &s[2..]),
        [b'0', b'b' | b'B', ..] => (2, &s[2..]),
        _ => (10, s.strip_prefix(['+', '-']).unwrap_or(s)),
    };
    if digits.is_empty() || !digits.chars().all(|d| d.is_digit(radix)) {
        return None;
    }
    let n = BigInt::parse_bytes(digits.as_bytes(), radix)?;
    Some(if s.starts_with('-') { -n } else { n })
}

fn convert(c: &mut Calls<'_>, value: u64, allow_number: bool) -> Result<BigInt, String> {
    let value = numbers::primitive(c, value, "number")?;
    convert_primitive(c.vm, value, allow_number)
}

fn convert_primitive(vm: &Vm, value: u64, allow_number: bool) -> Result<BigInt, String> {
    match value {
        FALSE | TRUE => Ok(BigInt::from(value == TRUE)),
        _ if let Some(n) = get_value(vm, value) => Ok(n),
        _ if let Some(NativeCell::String(s)) = vm.native_cell(value) => {
            parse(&s.to_string_lossy()).ok_or_else(|| "Invalid integer text for BigInt.".into())
        }
        _ if allow_number
            && let Some(n) = dec_f64(value)
            && n.fract() == 0. =>
        {
            BigInt::from_f64(n).ok_or_else(|| "Expected an integer for BigInt.".into())
        }
        _ => Err("Expected a BigInt, boolean or integer string.".into()),
    }
}

fn truncate(n: BigInt, bits: u64, signed: bool) -> Result<BigInt, String> {
    if bits == 0 {
        return Ok(BigInt::ZERO);
    }
    if bits > n.bits() && (signed || n.sign() != Sign::Minus) {
        return Ok(n);
    }
    if bits > MAX_BITS {
        return Err(TOO_LARGE.into());
    }
    let modulus = BigInt::from(1u8) << bits;
    let low = n & (&modulus - 1u8);
    Ok(if signed && low.bit(bits - 1) {
        low - modulus
    } else {
        low
    })
}

struct JsBigInt;
#[skathi_macros::aot_class(BigInt)]
impl JsBigInt {
    #[call]
    #[dispatch]
    fn intrinsic(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let first = args.first().copied().unwrap_or(UNDEF);
        let receiver = super::boxed::primitive(c, receiver);
        let n = match id {
            js::BIG_INT => convert(c, first, true)?,
            js::BIG_INT_AS_INT_N | js::BIG_INT_AS_UINT_N => {
                let width = numbers::coerce(c, first)?.trunc();
                if !width.is_nan() && !(0. ..=9007199254740991.).contains(&width) {
                    return Err("BigInt bit width must be a non-negative safe integer.".into());
                }
                let n = convert(c, args.get(1).copied().unwrap_or(UNDEF), false)?;
                truncate(n, width as u64, id == js::BIG_INT_AS_INT_N)?
            }
            js::BIG_INT_PROTO_TO_LOCALE_STRING
            | js::BIG_INT_PROTO_TO_STRING
            | js::BIG_INT_PROTO_VALUE_OF => {
                let n = get(c, receiver).ok_or("BigInt method requires a BigInt receiver.")?;
                if id == js::BIG_INT_PROTO_VALUE_OF {
                    return Ok(receiver);
                }
                let text = if id == js::BIG_INT_PROTO_TO_LOCALE_STRING {
                    super::locale::number(c, &n.to_string(), args)?
                } else {
                    let radix = if first == UNDEF {
                        10
                    } else {
                        numbers::coerce(c, first)? as u32
                    };
                    if !(2..=36).contains(&radix) {
                        return Err("BigInt.toString requires a radix from 2 to 36.".into());
                    }
                    n.to_str_radix(radix)
                };
                return Ok(c.vm.alloc_native(NativeCell::string(&text))?.bits);
            }
            _ => return Err("Unknown AOT BigInt method.".into()),
        };
        Ok(allocate(c.vm, n)?.bits)
    }
}

pub(super) fn constants(
    vm: &mut Vm,
    image: &Image<'_>,
    roots: &mut Vec<Value>,
) -> Result<Vec<u64>, String> {
    image
        .records(56, 4)?
        .chunks_exact(4)
        .map(|row| {
            let (digits, wide) = image
                .text_by_id(word(row, 0))
                .ok_or("Invalid AOT BigInt constant.")?;
            let text = if wide {
                String::from_utf16_lossy(
                    &digits
                        .chunks_exact(2)
                        .map(|d| u16::from_le_bytes([d[0], d[1]]))
                        .collect::<Vec<_>>(),
                )
            } else {
                String::from_utf8_lossy(&digits).into_owned()
            };
            let value = allocate(
                vm,
                parse(&text).ok_or("Invalid digits in AOT BigInt constant.")?,
            )?;
            let bits = value.bits;
            roots.push(value);
            Ok(bits)
        })
        .collect()
}

pub(super) fn constant(c: &Calls<'_>, index: u32) -> Result<u64, String> {
    c.constants
        .bigints
        .get(index as usize)
        .copied()
        .ok_or_else(|| "Invalid AOT BigInt index.".into())
}

type Ptr = *const *const RuntimeTable;

#[skathi_macros::aot_fn]
unsafe fn literal(p: Ptr, index: u32) -> u64 {
    // SAFETY: the active instance roots all image literals.
    let c = unsafe { calls(p) };
    constant(c, index).unwrap_or_else(|e| c.fail(e))
}

pub(super) fn compare(c: &Calls<'_>, n: &BigInt, other: u64) -> Option<Ordering> {
    if let Some(m) = get(c, other) {
        return Some(n.cmp(&m));
    }
    if let Some(NativeCell::String(s)) = c.vm.native_cell(other) {
        return parse(&s.to_string_lossy()).map(|m| n.cmp(&m));
    }
    let x = numbers::number(c, other).ok()?;
    if x.is_infinite() {
        return Some(if x.is_sign_positive() {
            Ordering::Less
        } else {
            Ordering::Greater
        });
    }
    let m = BigInt::from_f64(x)?;
    Some(
        n.cmp(&m)
            .then_with(|| 0_f64.partial_cmp(&x.fract()).unwrap()),
    )
}

fn shift(n: BigInt, amount: BigInt) -> Result<BigInt, String> {
    if n.is_zero() {
        return Ok(n);
    }
    if amount.sign() == Sign::Minus {
        return Ok(n
            >> amount
                .magnitude()
                .to_u64()
                .unwrap_or(MAX_BITS)
                .min(MAX_BITS));
    }
    let count = amount.to_u64().ok_or(TOO_LARGE)?;
    if count > MAX_BITS - n.bits() {
        return Err(TOO_LARGE.into());
    }
    Ok(n << count)
}

fn pow(base: BigInt, exponent: BigInt) -> Result<BigInt, String> {
    if exponent.sign() == Sign::Minus {
        return Err("A BigInt exponent cannot be negative.".into());
    }
    if exponent.is_zero() {
        return Ok(1.into());
    }
    if base.bits() <= 1 {
        return Ok(if base.sign() == Sign::Minus && !exponent.bit(0) {
            1.into()
        } else {
            base
        });
    }
    let n = exponent.to_u32().ok_or(TOO_LARGE)?;
    if (base.bits() - 1) * u64::from(n) >= MAX_BITS {
        return Err(TOO_LARGE.into());
    }
    Ok(base.pow(n))
}

fn calculate(op: usize, a: BigInt, b: BigInt) -> Result<BigInt, String> {
    Ok(match op {
        op::VALUE_ADD => a + b,
        op::VALUE_SUB => a - b,
        op::VALUE_MUL if a.bits() + b.bits() > MAX_BITS + 1 => return Err(TOO_LARGE.into()),
        op::VALUE_MUL => a * b,
        op::VALUE_DIV | op::VALUE_MOD if b.is_zero() => {
            return Err("Cannot divide a BigInt by zero.".into())
        }
        op::VALUE_DIV => a / b,
        op::VALUE_MOD => a % b,
        op::VALUE_POW => return pow(a, b),
        op::VALUE_BIT_AND => a & b,
        op::VALUE_BIT_OR => a | b,
        op::VALUE_BIT_XOR => a ^ b,
        op::VALUE_L_SHIFT => return shift(a, b),
        op::VALUE_R_SHIFT => return shift(a, -b),
        _ => return Err("Unsigned right shift is unavailable for BigInt. Use >>.".into()),
    })
}

pub(super) fn binary(c: &mut Calls<'_>, op: usize, a: BigInt, b: BigInt) -> Result<u64, String> {
    Ok(allocate(c.vm, calculate(op, a, b)?)?.bits)
}

pub(super) fn unary(c: &mut Calls<'_>, op: usize, a: BigInt) -> Result<u64, String> {
    let n = match op {
        op::VALUE_NEGATE => -a,
        op::VALUE_BIT_NOT => !a,
        op::INCREMENT => a + 1u8,
        op::DECREMENT => a - 1u8,
        _ => return Err("Unknown unary BigInt operation.".into()),
    };
    Ok(allocate(c.vm, n)?.bits)
}

#[skathi_macros::aot_fn]
unsafe fn new_integer(p: Ptr, bits: u64, signed: u32) -> super::OperationResult {
    // SAFETY: the stub supplies one unboxed word and its signedness.
    let c = unsafe { calls(p) };
    let value = if signed == 0 {
        from_u64(c, bits)
    } else {
        from_i64(c, bits as i64)
    }
    .unwrap_or_else(|e| c.fail(e));
    super::OperationResult {
        value,
        exception: 0,
    }
}

// The frame variants pass scratch space instead of an instance. A heap result is also
// valid in these slots, so keep GC ownership uniform and take the pinned instance.
#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn try_operation<const OP: usize>() {
    #[cfg(target_arch = "aarch64")]
    naked_asm!(
        "mov x3, x26",
        "b {calculate}",
        calculate = sym try_calculate::<OP>,
    );
    #[cfg(target_arch = "x86_64")]
    naked_asm!(
        "mov rcx, r13",
        "jmp {calculate}",
        calculate = sym try_calculate::<OP>,
    );
}

#[skathi_macros::aot_fn]
unsafe fn try_calculate<const OP: usize>(a: u64, b: u64, third: u64, p: Ptr) -> u64 {
    // SAFETY: the trampoline supplies the pinned instance, and inputs are live for this call.
    let c = unsafe { calls(p) };
    let Some(a) = get(c, a) else { return 0 };
    let result = if matches!(OP, op::VALUE_NEGATE | op::INCREMENT | op::DECREMENT) {
        unary(c, OP, a)
    } else {
        let Some(b) = get(c, b) else { return 0 };
        if matches!(
            OP,
            op::TRY_REMAINDER_OF_PRODUCT | op::TRY_MOD_BIG_INTS_BY_QUOTIENT
        ) {
            let Some(third) = get(c, third) else { return 0 };
            if OP == op::TRY_REMAINDER_OF_PRODUCT {
                if third.is_zero() || a.bits() + b.bits() > MAX_BITS {
                    return 0;
                }
                allocate(c.vm, (a * b) % third).map(|v| v.bits)
            } else {
                if b.is_zero() || b.bits() + third.bits() > MAX_BITS {
                    return 0;
                }
                allocate(c.vm, a - b * third).map(|v| v.bits)
            }
        } else {
            if matches!(OP, op::VALUE_DIV | op::VALUE_MOD) && b.is_zero() {
                return 0;
            }
            binary(c, OP, a, b)
        }
    };
    result.unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn copy_to_heap(p: Ptr, value: u64) -> u64 {
    // SAFETY: CopyBigIntToHeap is called before the active frame can be released.
    let c = unsafe { calls(p) };
    if !redjs::webapi::util::is_cell(value) || c.vm.native_cell(value).is_some() {
        return value;
    }
    let ptr = value as *const u64;
    // SAFETY: a cell outside the managed heap is a live AOT temporary with a cell header.
    let header = unsafe { ptr.read() };
    if header as u32 != 0 || Header::kind(header) != ty::HEAP_BIG_INT {
        return value;
    }
    // SAFETY: a JSBigInt temporary has a length word followed by at most 18 inline digits.
    let len = unsafe { ptr.add(1).read() } as u32 as usize;
    if len > 18 {
        return c.fail("Invalid BigInt temporary length.".into());
    }
    // SAFETY: the length was checked against the maximum product slot size.
    let n = read(unsafe { std::slice::from_raw_parts(ptr, 2 + len) });
    allocate(c.vm, n)
        .map(|v| v.bits)
        .unwrap_or_else(|e| c.fail(e))
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::TRY_ADD_BIG_INTS] = try_operation::<{ op::VALUE_ADD }> as *const ();
    slots[op::TRY_ADD_BIG_INTS_IN_FRAME] = slots[op::TRY_ADD_BIG_INTS];
    slots[op::TRY_SUB_BIG_INTS] = try_operation::<{ op::VALUE_SUB }> as *const ();
    slots[op::TRY_SUB_BIG_INTS_IN_FRAME] = slots[op::TRY_SUB_BIG_INTS];
    slots[op::TRY_MUL_BIG_INTS] = try_operation::<{ op::VALUE_MUL }> as *const ();
    slots[op::TRY_MUL_BIG_INTS_IN_FRAME] = slots[op::TRY_MUL_BIG_INTS];
    slots[op::TRY_DIV_BIG_INTS] = try_operation::<{ op::VALUE_DIV }> as *const ();
    slots[op::TRY_DIV_BIG_INTS_IN_FRAME] = slots[op::TRY_DIV_BIG_INTS];
    slots[op::TRY_MOD_BIG_INTS] = try_operation::<{ op::VALUE_MOD }> as *const ();
    slots[op::TRY_MOD_BIG_INTS_IN_FRAME] = slots[op::TRY_MOD_BIG_INTS];
    slots[op::TRY_REMAINDER_OF_PRODUCT] =
        try_operation::<{ op::TRY_REMAINDER_OF_PRODUCT }> as *const ();
    slots[op::TRY_MOD_BIG_INTS_BY_QUOTIENT] =
        try_operation::<{ op::TRY_MOD_BIG_INTS_BY_QUOTIENT }> as *const ();
    slots[op::TRY_MOD_BIG_INTS_BY_QUOTIENT_IN_FRAME] =
        try_operation::<{ op::TRY_MOD_BIG_INTS_BY_QUOTIENT }> as *const ();
    slots[op::TRY_NEGATE_BIG_INT] = try_operation::<{ op::VALUE_NEGATE }> as *const ();
    slots[op::TRY_NEGATE_BIG_INT_IN_FRAME] = slots[op::TRY_NEGATE_BIG_INT];
    slots[op::TRY_INCREMENT_BIG_INT] = try_operation::<{ op::INCREMENT }> as *const ();
    slots[op::TRY_INCREMENT_BIG_INT_IN_FRAME] = slots[op::TRY_INCREMENT_BIG_INT];
    slots[op::TRY_DECREMENT_BIG_INT] = try_operation::<{ op::DECREMENT }> as *const ();
    slots[op::TRY_DECREMENT_BIG_INT_IN_FRAME] = slots[op::TRY_DECREMENT_BIG_INT];
    slots[op::TRY_REMAINDER_OF_PRODUCT_IN_FRAME] =
        try_operation::<{ op::TRY_REMAINDER_OF_PRODUCT }> as *const ();
    slots[op::COPY_BIG_INT_TO_HEAP] = copy_to_heap as *const ();
    slots[op::BIG_INT_CONSTANT] = literal as *const ();
    slots[op::NEW_BIG_INT64] = new_integer as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::tests::fixture;

    #[test]
    fn integer_text_and_narrowing() {
        for invalid in ["+", "-", "1.0", "0x", "0o8", "-0b1", "2n", "1e4", "1_000"] {
            assert!(parse(invalid).is_none(), "{invalid}");
        }
        assert_eq!(parse("  +10\u{feff}"), Some(10.into()));
        assert_eq!(parse("0xff"), Some(255.into()));
        assert_eq!(parse(" \t"), Some(BigInt::ZERO));
        assert_eq!(truncate((-257).into(), 8, false).unwrap(), 255.into());
        assert_eq!(truncate(128.into(), 8, true).unwrap(), (-128).into());
        assert_eq!(truncate((-128).into(), 8, true).unwrap(), (-128).into());
        assert_eq!(truncate((-1).into(), 0, false).unwrap(), BigInt::ZERO);
        assert!(truncate((-1).into(), 1 << 40, false).is_err());
        assert_eq!(truncate((-1).into(), 1 << 40, true).unwrap(), (-1).into());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_bigint_constructor_and_widths_preserve_large_integers() {
        fixture(
            r#"(s:string,k:string) { const n = BigInt(s); return BigInt[k](64,n).valueOf().toString(16); }"#,
            |m, f| {
                for (method, expected) in [("asIntN", "-1"), ("asUintN", "ffffffffffffffff")] {
                    let source = m.string("340282366920938463463374607431768211455").unwrap();
                    let method = m.string(method).unwrap();
                    // SAFETY: the entry narrows the supplied integer text before formatting it.
                    let value = unsafe { m.call(f, &[source, method]) }.unwrap();
                    assert_eq!(m.text(&value).unwrap(), expected);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_bigint_literals_arithmetic_and_coercion() {
        fixture(
            r#"(s:string) { const x = BigInt(s); const y = 123456789012345678901234567890n; return (x + y).toString(); }"#,
            |m, f| {
                m.vm.collect(true);
                let source = m.string("111111111111111111111111111111").unwrap();
                // SAFETY: the image reads an immutable BigInt literal and adds one integer.
                let value = unsafe { m.call(f, &[source]) }.unwrap();
                assert_eq!(m.text(&value).unwrap(), "234567900123456790012345679001");
            },
        );
        fixture(
            r#"(s:string) { const n=BigInt(s); return typeof n + ":" + String((n << 80n) >> 76n); }"#,
            |m, f| {
                let source = m.string("-12").unwrap();
                // SAFETY: both shift counts are positive integer constants.
                let value = unsafe { m.call(f, &[source]) }.unwrap();
                assert_eq!(m.text(&value).unwrap(), "bigint:-192");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_bigint_compare_and_remainder() {
        fixture(
            r#"(s:string) { let x = BigInt(s); const z = x++; return x > z && (x as unknown) == "9007199254740993" && x !== z && z === 9007199254740992n && x > 9007199254740992; }"#,
            |m, f| {
                let source = m.string("9007199254740992").unwrap();
                // SAFETY: the entry compares integer values on either side of the safe integer bound.
                let value = unsafe { m.call(f, &[source]) }.unwrap();
                assert_eq!(value.bits, TRUE);
            },
        );
        fixture(
            r#"(s:string) { const n=BigInt(s); return ((n*n)%97n).toString(); }"#,
            |m, f| {
                let source = m.string("123456789012345678901234567890").unwrap();
                // SAFETY: both operands are BigInts and the divisor is nonzero.
                let value = unsafe { m.call(f, &[source]) }.unwrap();
                let n = parse("123456789012345678901234567890").unwrap();
                assert_eq!(m.text(&value).unwrap(), ((&n * &n) % 97u8).to_string());
            },
        );
    }
}
