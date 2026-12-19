use super::Validity;

fn number(s: &str) -> Option<f64> {
    let v = s.parse::<f64>().ok()?;
    (v.is_finite()
        && !s.starts_with('+')
        && !s.ends_with('.')
        && !s.contains(".e")
        && !s.contains(".E"))
    .then_some(v)
}

pub(super) fn parse(ty: &str, s: &str) -> Option<f64> {
    if matches!(ty, "range" | "number") {
        return number(s);
    }
    let kind = sk_elements::datetime::Kind::of(ty)?;
    Some((kind.parse(s)? - kind.origin()) as f64 / kind.scale() as f64)
}

pub(super) fn check(
    v: &mut Validity,
    ty: &str,
    value: &str,
    min: Option<&str>,
    max: Option<&str>,
    step: Option<&str>,
    initial: Option<&str>,
) {
    if let Some(kind) = sk_elements::datetime::Kind::of(ty) {
        let spec = sk_elements::datetime::Spec::new(kind, min, max, step, initial);
        v.ranged =
            min.and_then(|s| kind.parse(s)).is_some() || max.and_then(|s| kind.parse(s)).is_some();
        if let Some(n) = kind.parse(value) {
            v.under = n < spec.min;
            v.over = n > spec.max;
            if ty == "time" && spec.min > spec.max {
                v.under &= v.over;
                v.over = v.under;
            }
            v.step = spec.step.is_some_and(|step| (n - spec.base) % step != 0);
        }
        return;
    }
    let bound = |s: &str| parse(ty, s);
    let min = min.and_then(bound);
    let max = max.and_then(bound);
    v.ranged = min.is_some() || max.is_some() || ty == "range";
    let Some(x) = bound(value) else { return };
    v.under = min.is_some_and(|min| x < min);
    v.over = max.is_some_and(|max| x > max);
    if step.is_some_and(|s| s.eq_ignore_ascii_case("any")) {
        return;
    }
    let step = step.and_then(number).filter(|&x| x > 0.).unwrap_or(1.);
    let base = min.or_else(|| initial.and_then(bound)).unwrap_or(0.);
    let delta = x - base;
    let residual = (delta - (delta / step).round() * step).abs();
    v.step = residual > 4. * f64::EPSILON * (x.abs() + base.abs() + delta.abs());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn step_units_and_origins() {
        for (ty, value, step, initial, mismatch) in [
            ("week", "1970-W01", "2", "", false),
            ("week", "1969-W52", "2", "", true),
            ("month", "1971-02", "3", "1970-02", false),
            ("date", "2024-03-01", "2", "2024-02-28", false),
            ("date", "2024-02-29", "2", "2024-02-28", true),
            ("time", "00:01:00.001", "", "", true),
            ("time", "00:01:00.001", "0.001", "", false),
            (
                "datetime-local",
                "2024-04-01T00:00",
                "120",
                "2024-03-31T23:59",
                true,
            ),
            ("number", "0.3", "0.1", "0.1", false),
            ("number", "0.301", "0.1", "0.1", true),
            ("number", "1.5", "any", "", false),
        ] {
            let mut v = Validity::default();
            check(&mut v, ty, value, None, None, Some(step), Some(initial));
            assert_eq!(v.step, mismatch, "{ty} {value}");
        }
        assert!(parse("date", "1900-02-29").is_none());
        assert!(parse("date", "2000-02-29").is_some());
        assert!(parse("week", "2021-W53").is_none());
        assert!(parse("week", "2020-W53").is_some());
        assert!(parse("time", "24:00").is_none());
    }
    #[test]
    fn overnight_range_and_minimum_step_base() {
        for (s, invalid) in [("23:00", false), ("01:00", false), ("12:00", true)] {
            let mut v = Validity::default();
            check(&mut v, "time", s, Some("22:00"), Some("02:00"), None, None);
            assert_eq!((v.under, v.over), (invalid, invalid));
        }
        let mut v = Validity::default();
        check(
            &mut v,
            "number",
            "5",
            Some("1"),
            Some("4"),
            Some("2"),
            Some("0"),
        );
        assert!(v.over && !v.under && !v.step);
    }
}
