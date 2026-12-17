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

fn digits(s: &str, count: usize) -> Option<i64> {
    (s.len() == count && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?
}

fn year(s: &str) -> Option<i64> {
    (s.len() >= 4).then_some(())?;
    digits(s, s.len()).filter(|y| (1..=275760).contains(y))
}

fn month(s: &str) -> Option<(i64, i64)> {
    let (y, m) = s.split_once('-')?;
    Some((year(y)?, digits(m, 2).filter(|m| (1..=12).contains(m))?))
}

fn jan1(year: i64) -> i64 {
    let y = year - 1;
    365 * y + y / 4 - y / 100 + y / 400
}

fn day(s: &str) -> Option<i64> {
    let (ym, d) = s.rsplit_once('-')?;
    let (y, m) = month(ym)?;
    let days = [
        31,
        jan1(y + 1) - jan1(y) - 337,
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let i = (m - 1) as usize;
    let d = digits(d, 2).filter(|d| (1..=days[i]).contains(d))?;
    Some(jan1(y) - jan1(1970) + days[..i].iter().sum::<i64>() + d - 1)
}

fn week(s: &str) -> Option<i64> {
    let (y, w) = s.split_once("-W")?;
    let y = year(y)?;
    // Week one contains January 4. Day zero (0001-01-01) was a Monday.
    let first = |y| (jan1(y) + 3) / 7;
    let w = digits(w, 2).filter(|w| (1..=first(y + 1) - first(y)).contains(w))?;
    Some(first(y) - first(1970) + w - 1)
}

fn time(s: &str) -> Option<i64> {
    let (h, rest) = s.split_once(':')?;
    let (m, sec) = rest.split_once(':').unwrap_or((rest, "00"));
    let (sec, ms) = match sec.split_once('.') {
        None => (sec, 0),
        Some((sec, frac)) if (1..=3).contains(&frac.len()) => (
            sec,
            digits(frac, frac.len())? * 10_i64.pow(3 - frac.len() as u32),
        ),
        _ => return None,
    };
    let h = digits(h, 2).filter(|&v| v < 24)?;
    let m = digits(m, 2).filter(|&v| v < 60)?;
    let sec = digits(sec, 2).filter(|&v| v < 60)?;
    Some(((h * 60 + m) * 60 + sec) * 1000 + ms)
}

// Express dates and weeks relative to their own step base, in units of one step.
pub(super) fn parse(ty: &str, s: &str) -> Option<f64> {
    Some(match ty {
        "time" => time(s)? as f64 / 1000.,
        "datetime-local" => {
            let (d, t) = s.split_once(['T', ' '])?;
            (day(d)? * 86_400_000 + time(t)?) as f64 / 1000.
        }
        "month" => {
            let (y, m) = month(s)?;
            ((y - 1970) * 12 + m - 1) as f64
        }
        "date" => day(s)? as f64,
        "week" => week(s)? as f64,
        "range" | "number" => number(s)?,
        _ => return None,
    })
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
    let bound = |s: &str| parse(ty, s);
    let min = min.and_then(bound);
    let max = max.and_then(bound);
    v.ranged = min.is_some() || max.is_some() || ty == "range";
    let Some(x) = bound(value) else { return };
    v.under = min.is_some_and(|min| x < min);
    v.over = max.is_some_and(|max| x > max);
    if ty == "time" && min.zip(max).is_some_and(|(lo, hi)| lo > hi) {
        v.under &= v.over;
        v.over = v.under;
    }
    if step.is_some_and(|s| s.eq_ignore_ascii_case("any")) {
        return;
    }
    let step = step.and_then(number).filter(|&x| x > 0.).unwrap_or(
        if matches!(ty, "time" | "datetime-local") {
            60.
        } else {
            1.
        },
    );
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
