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
    let d = digits(d, 2).filter(|d| (1..=days_in_month(y, m)).contains(d))?;
    Some(days(y, m, d))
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

pub const DAY: i64 = 86_400_000;
pub const WEEK: i64 = 7 * DAY;
pub const MIN_DAY: i64 = -719162;
pub const MAX_DAY: i64 = 100_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Date,
    Month,
    Week,
    Time,
    Local,
}

pub fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 => jan1(y + 1) - jan1(y) - 337,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

pub fn days(y: i64, m: i64, d: i64) -> i64 {
    jan1(y) - jan1(1970) + (1..m).map(|i| days_in_month(y, i)).sum::<i64>() + d - 1
}

pub fn ymd(day: i64) -> (i64, i64, i64) {
    let n = day + jan1(1970);
    let mut y = n * 400 / 146097 + 1;
    while jan1(y) > n {
        y -= 1;
    }
    while jan1(y + 1) <= n {
        y += 1;
    }
    let mut d = n - jan1(y) + 1;
    let mut m = 1;
    while d > days_in_month(y, m) {
        d -= days_in_month(y, m);
        m += 1;
    }
    (y, m, d)
}

pub fn shift_month(day: i64, delta: i64) -> i64 {
    let (y, m, d) = ymd(day);
    let index = (y * 12 + m - 1 + delta).clamp(12, 275760 * 12 + 8);
    let (y, m) = (index / 12, index % 12 + 1);
    days(y, m, d.min(days_in_month(y, m))).min(MAX_DAY)
}

pub fn monday(day: i64) -> i64 {
    day - (day + 3).rem_euclid(7)
}

pub fn iso_week(day: i64) -> (i64, i64) {
    let start = monday(day);
    let year = ymd(start + 3).0;
    (year, 1 + (start - monday(days(year, 1, 4))) / 7)
}

fn clock(ms: i64) -> String {
    let mut out = format!("{:02}:{:02}", ms / 3_600_000, ms / 60_000 % 60);
    if ms % 60_000 != 0 {
        out.push_str(&format!(":{:02}", ms / 1000 % 60));
        if ms % 1000 != 0 {
            out.push_str(format!(".{:03}", ms % 1000).trim_end_matches('0'));
        }
    }
    out
}

impl Kind {
    pub fn of(ty: &str) -> Option<Self> {
        Some(match ty.to_ascii_lowercase().as_str() {
            "date" => Self::Date,
            "month" => Self::Month,
            "week" => Self::Week,
            "time" => Self::Time,
            "datetime-local" => Self::Local,
            _ => return None,
        })
    }

    pub fn has_time(self) -> bool {
        matches!(self, Self::Time | Self::Local)
    }
    pub fn origin(self) -> i64 {
        if self == Self::Week {
            -3 * DAY
        } else {
            0
        }
    }
    pub fn scale(self) -> i64 {
        match self {
            Self::Month => 1,
            Self::Week => WEEK,
            Self::Date => DAY,
            _ => 1000,
        }
    }
    pub fn limits(self) -> (i64, i64) {
        match self {
            Self::Month => (-1969 * 12, (275760 - 1970) * 12 + 8),
            Self::Time => (0, DAY - 1),
            Self::Week => (MIN_DAY * DAY, monday(MAX_DAY) * DAY),
            _ => (MIN_DAY * DAY, MAX_DAY * DAY),
        }
    }

    pub fn parse(self, s: &str) -> Option<i64> {
        let n = match self {
            Self::Time => time(s)?,
            Self::Local => {
                let (d, t) = s.split_once(['T', ' '])?;
                day(d)? * DAY + time(t)?
            }
            Self::Date => day(s)? * DAY,
            Self::Month => {
                let (y, m) = month(s)?;
                (y - 1970) * 12 + m - 1
            }
            Self::Week => week(s)? * WEEK + self.origin(),
        };
        let (lo, hi) = self.limits();
        (lo..=hi).contains(&n).then_some(n)
    }

    pub fn date_ms(self, n: i64) -> i64 {
        if self == Self::Month {
            days(1970 + n.div_euclid(12), n.rem_euclid(12) + 1, 1) * DAY
        } else {
            n
        }
    }

    pub fn from_ms(self, ms: i64) -> i64 {
        let day = ms.div_euclid(DAY);
        match self {
            Self::Time => ms.rem_euclid(DAY),
            Self::Month => {
                let (y, m, _) = ymd(day);
                (y - 1970) * 12 + m - 1
            }
            Self::Week => monday(day) * DAY,
            Self::Date => day * DAY,
            Self::Local => ms,
        }
    }

    pub fn sanitize(self, raw: &str) -> String {
        match self.parse(raw) {
            None => String::new(),
            Some(n) if self == Self::Local => self.format(n),
            Some(_) => raw.to_owned(),
        }
    }

    pub fn format(self, n: i64) -> String {
        let (lo, hi) = self.limits();
        if !(lo..=hi).contains(&n) {
            return String::new();
        }
        let ms = self.date_ms(n);
        let day = ms.div_euclid(DAY);
        let (y, m, d) = ymd(day);
        match self {
            Self::Time => clock(ms),
            Self::Month => format!("{y:04}-{m:02}"),
            Self::Week => {
                let (y, w) = iso_week(day);
                format!("{y:04}-W{w:02}")
            }
            Self::Date => format!("{y:04}-{m:02}-{d:02}"),
            Self::Local => format!("{y:04}-{m:02}-{d:02}T{}", clock(ms.rem_euclid(DAY))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub kind: Kind,
    pub min: i64,
    pub max: i64,
    pub base: i64,
    pub step: Option<i64>,
}

impl Spec {
    pub fn new(
        kind: Kind,
        min: Option<&str>,
        max: Option<&str>,
        step: Option<&str>,
        initial: Option<&str>,
    ) -> Self {
        let (lo, hi) = kind.limits();
        let min = min.and_then(|s| kind.parse(s));
        let base = min
            .or_else(|| initial.and_then(|s| kind.parse(s)))
            .unwrap_or(kind.origin());
        let step = if step.is_some_and(|s| s.eq_ignore_ascii_case("any")) {
            None
        } else {
            let raw = step
                .and_then(|s| crate::text_input::number::parse(Some(s)))
                .filter(|n| *n > 0.)
                .unwrap_or(if kind.has_time() { 60. } else { 1. });
            let units = if kind.has_time() {
                raw
            } else {
                raw.round().max(1.)
            };
            Some(((units * kind.scale() as f64).round() as i64).clamp(1, i64::MAX / 4))
        };
        Self {
            kind,
            min: min.unwrap_or(lo),
            max: max.and_then(|s| kind.parse(s)).unwrap_or(hi),
            base,
            step,
        }
    }

    pub fn allowed(self, n: i64) -> bool {
        let (lo, hi) = self.kind.limits();
        let within = if self.kind == Kind::Time && self.min > self.max {
            n >= self.min || n <= self.max
        } else {
            (self.min..=self.max).contains(&n)
        };
        (lo..=hi).contains(&n) && within && self.step.is_none_or(|step| (n - self.base) % step == 0)
    }

    pub fn nearest(self, n: i64) -> Option<i64> {
        let unit = self.step.unwrap_or(if self.kind.has_time() {
            1
        } else {
            self.kind.scale()
        });
        let snap = |lo: i64, hi: i64| {
            if lo > hi {
                return None;
            }
            let first = lo + (self.base - lo).rem_euclid(unit);
            let last = hi - (hi - self.base).rem_euclid(unit);
            if first > last {
                return None;
            }
            let offset = (n.clamp(first, last) - first + unit / 2) / unit;
            Some(first + offset * unit)
        };
        if self.kind == Kind::Time && self.min > self.max {
            [snap(0, self.max), snap(self.min, DAY - 1)]
                .into_iter()
                .flatten()
                .min_by_key(|x| x.abs_diff(n))
        } else {
            snap(self.min, self.max)
        }
    }

    pub fn stepped(self, value: &str, count: i32) -> Option<String> {
        let unit = self.step?;
        let current = self.kind.parse(value);
        let n = current.unwrap_or(0);
        let rem = (n - self.base).rem_euclid(unit);
        let mut delta = count as i64;
        if rem != 0 && delta < 0 {
            delta += 1
        }
        let target = (n - rem).saturating_add(delta.saturating_mul(unit));
        let next = self
            .nearest(target)
            .filter(|&x| current.is_none() || (count > 0 && x >= n) || (count < 0 && x <= n));
        Some(next.map_or_else(|| value.to_owned(), |x| self.kind.format(x)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;

    #[test]
    fn script_values_keep_valid_spelling_except_local() {
        for (kind, raw) in [
            (Date, "02026-12-15"),
            (Time, "14:30:00"),
            (Month, "02026-12"),
            (Week, "02026-W51"),
        ] {
            assert_eq!(kind.sanitize(raw), raw);
        }
        assert_eq!(Local.sanitize("2026-12-15 14:30:00"), "2026-12-15T14:30");
        assert_eq!(Time.sanitize("24:00"), "");
    }

    #[test]
    fn normalized_values_and_numbers() {
        for (kind, raw, normalized) in [
            (Date, "2024-02-29", "2024-02-29"),
            (Local, "1969-12-31 23:59:59.120", "1969-12-31T23:59:59.12"),
            (Time, "01:02:00.000", "01:02"),
            (Month, "1969-12", "1969-12"),
            (Week, "1970-W01", "1970-W01"),
        ] {
            let n = kind.parse(raw).unwrap();
            assert_eq!(kind.format(n), normalized);
            assert_eq!(kind.from_ms(kind.date_ms(n)), n);
        }
        assert_eq!(Month.parse("1969-12"), Some(-1));
        assert_eq!(Week.parse("1970-W01"), Some(-3 * DAY));
        assert_eq!(Local.parse("1969-12-31T23:59:59.999"), Some(-1));
        for (kind, raw) in [
            (Date, "0000-01-01"),
            (Date, "2026-02-29"),
            (Date, "2026-3-15"),
            (Week, "2021-W53"),
            (Time, "24:00"),
            (Time, "12:00:00.1234"),
            (Local, "2026-12-15T12:00Z"),
            (Month, "2026-13"),
        ] {
            assert!(kind.parse(raw).is_none());
        }
    }

    #[test]
    fn week_year_and_gregorian_boundaries() {
        assert_eq!(iso_week(days(2021, 1, 1)), (2020, 53));
        assert_eq!(iso_week(days(2018, 12, 31)), (2019, 1));
        for day in MIN_DAY..MIN_DAY + 146097 {
            let (y, m, d) = ymd(day);
            assert_eq!(days(y, m, d), day);
        }
        assert_eq!(ymd(MAX_DAY), (275760, 9, 13));
        assert_eq!(ymd(shift_month(days(2024, 1, 31), 1)), (2024, 2, 29));
        assert_eq!(ymd(shift_month(days(2024, 2, 29), 12)), (2025, 2, 28));
    }

    #[test]
    fn stepping_and_clamping() {
        for (kind, before, after) in [
            (Week, "2020-W53", "2021-W01"),
            (Date, "2024-02-29", "2024-03-01"),
            (Local, "2026-12-31T23:59", "2027-01-01T00:00"),
            (Month, "2026-12", "2027-01"),
        ] {
            let spec = Spec::new(kind, None, None, None, None);
            assert_eq!(spec.stepped(before, 1).as_deref(), Some(after));
            assert_eq!(spec.stepped(after, -1).as_deref(), Some(before));
        }
        let spec = Spec::new(
            Date,
            Some("2026-12-01"),
            Some("2026-12-10"),
            Some("2"),
            None,
        );
        assert_eq!(spec.stepped("2026-12-04", 1).as_deref(), Some("2026-12-05"));
        assert_eq!(
            spec.stepped("2026-12-04", -1).as_deref(),
            Some("2026-12-03")
        );
        assert_eq!(
            spec.stepped("2026-12-03", i32::MAX).as_deref(),
            Some("2026-12-09")
        );
        assert_eq!(
            spec.stepped("2026-12-03", i32::MIN).as_deref(),
            Some("2026-12-01")
        );
        let overnight = Spec::new(Time, Some("22:00"), Some("02:00"), Some("900"), None);
        assert!(overnight.allowed(0));
        assert!(!overnight.allowed(12 * 3_600_000));
        assert!(!overnight.allowed(60_000));
        assert!(Spec::new(Time, None, None, Some("any"), None)
            .stepped("", 1)
            .is_none());
    }
}
