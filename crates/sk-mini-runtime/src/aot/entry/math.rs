use super::{arrays, numbers, Calls, Instance, Value, ENTRY_COUNT};
use crate::aot::abi::js;
use crate::aot::abi::op;
use num_bigint::{BigInt, Sign};
use num_traits::ToPrimitive;
use redjs::webapi::util::{dec_f64, UNDEF};
use std::f64::consts;

const MATH: u32 = js::MATH;
impl Instance<'_> {
    pub(super) fn bind_math(&mut self) -> Result<(), String> {
        for (owner, constants) in [
            (
                MATH,
                [
                    ("E", consts::E),
                    ("LN10", consts::LN_10),
                    ("LN2", consts::LN_2),
                    ("LOG10E", consts::LOG10_E),
                    ("LOG2E", consts::LOG2_E),
                    ("PI", consts::PI),
                    ("SQRT1_2", consts::FRAC_1_SQRT_2),
                    ("SQRT2", consts::SQRT_2),
                ],
            ),
            (
                js::NUMBER,
                [
                    ("EPSILON", f64::EPSILON),
                    ("MAX_SAFE_INTEGER", 9007199254740991.),
                    ("MAX_VALUE", f64::MAX),
                    ("MIN_SAFE_INTEGER", -9007199254740991.),
                    ("MIN_VALUE", f64::from_bits(1)),
                    ("NaN", f64::NAN),
                    ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
                    ("POSITIVE_INFINITY", f64::INFINITY),
                ],
            ),
        ] {
            let base = self.bindings.intrinsics[&owner].bits;
            for (name, value) in constants {
                let key = self.layout.intern(&self.image, name)?;
                let registry = &mut self.vm.native_cells;
                registry
                    .members
                    .entry(base)
                    .or_default()
                    .insert(key, Value::number(value).bits);
                registry.added_keys.entry(base).or_default().push(key);
                registry.descriptors.entry(base).or_default().insert(key, 0);
            }
        }
        for (name, n) in [("NaN", f64::NAN), ("Infinity", f64::INFINITY)] {
            let key = self.layout.intern(&self.image, name)?;
            self.globals.set(&mut self.vm, key, Value::number(n).bits)?;
        }
        Ok(())
    }
}

fn round(n: f64) -> f64 {
    let fraction = n.fract();
    if fraction >= 0.5 {
        n.trunc() + 1.
    } else if fraction < -0.5 {
        n.trunc() - 1.
    } else {
        n.trunc()
    }
}

#[skathi_macros::aot_fn]
fn f16round(n: f64) -> f64 {
    half::f16::from_f64(n).to_f64()
}

// All finite doubles are integer multiples of 2^-1074. Round only once, after cancellation.
struct PreciseSum {
    total: BigInt,
    special: f64,
    negative_zero: bool,
}

impl PreciseSum {
    fn new() -> Self {
        Self {
            total: BigInt::ZERO,
            special: 0.,
            negative_zero: true,
        }
    }
    fn add(&mut self, value: u64) -> Result<(), String> {
        let n = dec_f64(value).ok_or("Math.sumPrecise expects an iterable of numbers.")?;
        if !n.is_finite() {
            self.special += n;
            return Ok(());
        }
        self.negative_zero &= n.to_bits() == (-0_f64).to_bits();
        let bits = n.abs().to_bits();
        let exponent = (bits >> 52) as usize;
        let significand = bits & ((1 << 52) - 1) | (u64::from(exponent != 0) << 52);
        let term = BigInt::from(significand) << exponent.saturating_sub(1);
        if n < 0. {
            self.total -= term;
        } else {
            self.total += term;
        }
        Ok(())
    }
    fn result(self) -> f64 {
        let Self {
            total,
            special,
            negative_zero,
        } = self;
        if special != 0. {
            return special;
        }
        if negative_zero {
            return -0.;
        }
        let abs = total.magnitude();
        let shift = abs.bits().saturating_sub(53);
        let mut significand = (abs >> shift).to_u64().unwrap();
        if shift > 0
            && abs.bit(shift - 1)
            && (significand & 1 != 0 || abs.trailing_zeros().unwrap() < shift - 1)
        {
            significand += 1;
        }
        let magnitude = if shift > 2045 {
            f64::INFINITY
        } else {
            f64::from_bits((shift << 52) + significand)
        };
        if total.sign() == Sign::Minus {
            -magnitude
        } else {
            magnitude
        }
    }
}

fn many(c: &mut Calls<'_>, id: u32, args: &[u64]) -> Result<f64, String> {
    let mut result = match id {
        js::MATH_MAX => f64::NEG_INFINITY,
        js::MATH_MIN => f64::INFINITY,
        _ => 0.,
    };
    for &arg in args {
        let n = numbers::coerce(c, arg)?;
        if id == js::MATH_HYPOT {
            result = result.hypot(n);
        } else if n.is_nan()
            || if id == js::MATH_MAX {
                n.total_cmp(&result).is_gt()
            } else {
                n.total_cmp(&result).is_lt()
            } && !result.is_nan()
        {
            result = n;
        }
    }
    Ok(result)
}

struct Math;
#[skathi_macros::aot_class(Math)]
impl Math {
    #[dispatch]
    fn intrinsic(c: &mut Calls<'_>, id: u32, _receiver: u64, args: &[u64]) -> Result<u64, String> {
        let arg = |i| args.get(i).copied().unwrap_or(UNDEF);
        let n = match id {
            js::MATH_HYPOT | js::MATH_MAX | js::MATH_MIN => many(c, id, args)?,
            js::MATH_RANDOM => fastrand::f64(),
            js::MATH_SUM_PRECISE => {
                let mut sum = PreciseSum::new();
                arrays::consume(c, arg(0), |_, item| sum.add(item))?;
                sum.result()
            }
            _ => {
                let x = numbers::coerce(c, arg(0))?;
                match id {
                    js::MATH_ABS => x.abs(),
                    js::MATH_ACOS => x.acos(),
                    js::MATH_ACOSH => x.acosh(),
                    js::MATH_ASIN => x.asin(),
                    js::MATH_ASINH => x.asinh(),
                    js::MATH_ATAN => x.atan(),
                    js::MATH_ATAN2 => x.atan2(numbers::coerce(c, arg(1))?),
                    js::MATH_ATANH => x.atanh(),
                    js::MATH_CBRT => x.cbrt(),
                    js::MATH_CEIL => x.ceil(),
                    js::MATH_CLZ32 => (numbers::int32(x) as u32).leading_zeros() as f64,
                    js::MATH_COS => x.cos(),
                    js::MATH_COSH => x.cosh(),
                    js::MATH_EXP => x.exp(),
                    js::MATH_EXPM1 => x.exp_m1(),
                    js::MATH_F16ROUND => f16round(x),
                    js::MATH_FLOOR => x.floor(),
                    js::MATH_FROUND => x as f32 as f64,
                    js::MATH_IMUL => (numbers::int32(x) as i32)
                        .wrapping_mul(numbers::int32(numbers::coerce(c, arg(1))?) as i32)
                        as f64,
                    js::MATH_LOG => x.ln(),
                    js::MATH_LOG10 => x.log10(),
                    js::MATH_LOG1P => x.ln_1p(),
                    js::MATH_LOG2 => x.log2(),
                    js::MATH_POW => crate::aot::table::pow(x, numbers::coerce(c, arg(1))?),
                    js::MATH_ROUND => round(x),
                    js::MATH_SIGN if x == 0. => x,
                    js::MATH_SIGN => x.signum(),
                    js::MATH_SIN => x.sin(),
                    js::MATH_SINH => x.sinh(),
                    js::MATH_SQRT => x.sqrt(),
                    js::MATH_TAN => x.tan(),
                    js::MATH_TANH => x.tanh(),
                    js::MATH_TRUNC => x.trunc(),
                    _ => return Err("Unknown AOT Math operation.".into()),
                }
            }
        };
        Ok(Value::number(n).bits)
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::MATH_F16_ROUND] = f16round as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::tests::fixture;

    #[test]
    fn exact_sums_keep_subnormals_and_round_ties_after_cancellation() {
        let sum = |values: &[f64]| {
            let mut sum = PreciseSum::new();
            for &value in values {
                sum.add(Value::number(value).bits).unwrap();
            }
            sum.result()
        };
        assert_eq!(sum(&[1e50, 1., -1e50]), 1.);
        assert_eq!(sum(&[f64::MAX, f64::MAX, -f64::MAX]), f64::MAX);
        assert_eq!(sum(&[f64::MAX, f64::MAX]), f64::INFINITY);
        assert_eq!(sum(&[f64::from_bits(1), f64::from_bits(2)]).to_bits(), 3);
        assert_eq!(sum(&[1., f64::EPSILON / 2.]), 1.);
        assert_eq!(
            sum(&[1., f64::EPSILON / 2., f64::from_bits(1)]),
            1. + f64::EPSILON
        );
        assert!(sum(&[]).is_sign_negative());
        assert!(!sum(&[1., -1.]).is_sign_negative());
        assert!(sum(&[f64::INFINITY, f64::NEG_INFINITY]).is_nan());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_dynamic_math_preserves_signs_and_converts_arguments() {
        fixture(
            "(k:string,x:number,y:number){return Math[k](x,y);}",
            |m, f| {
                for (key, x, y, expected) in [
                    ("max", -0., 0., 0.),
                    ("min", 0., -0., -0.),
                    ("round", -0.5, 0., -0.),
                    ("round", 0.5f64.next_down(), 0., 0.),
                    ("round", -1.5, 0., -1.),
                    ("imul", 4294967295., 5., -5.),
                    ("clz32", 1., 0., 31.),
                    ("hypot", 3., 4., 5.),
                    ("f16round", 1.00048828125, 0., 1.),
                    ("sign", -0., 1., -0.),
                    ("atan2", -0., -0., -consts::PI),
                ] {
                    let k = m.string(key).unwrap();
                    // SAFETY: the generated entry looks up a Math method and applies it to numbers.
                    let value =
                        unsafe { m.call(f, &[k, Value::number(x), Value::number(y)]) }.unwrap();
                    assert_eq!(
                        value.as_number().unwrap().to_bits(),
                        expected.to_bits(),
                        "{key}"
                    );
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_math_direct_binary16() {
        fixture("(n:number){return Math.f16round(n);}", |m, f| {
            // SAFETY: the generated entry accepts a single boxed number.
            let value = unsafe { m.call(f, &[Value::number(1.0006)]) }.unwrap();
            assert_eq!(value.as_number(), Some(1.0009765625));
        });
    }
}
