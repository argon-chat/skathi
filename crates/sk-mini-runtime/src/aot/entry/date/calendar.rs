use super::{locale, MS_PER_DAY};
use crate::aot::abi::js;
use regex_lite::Regex;
use std::sync::LazyLock;

pub(super) const LIMIT: f64 = 8_640_000_000_000_000.;
const DAYS_TO_EPOCH: i64 = 719_468;
const DAYS_PER_400_YEARS: i64 = 146_097;
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub(super) fn clip(ms: f64) -> f64 {
    if ms.abs() <= LIMIT {
        ms.trunc() + 0.
    } else {
        f64::NAN
    }
}

pub(super) fn parts(ms: i64) -> [i64; 7] {
    // Count March-based 400-year cycles so leap days fall at the end of a year.
    let days = ms.div_euclid(MS_PER_DAY) + DAYS_TO_EPOCH;
    let cycle = days.div_euclid(DAYS_PER_400_YEARS);
    let day = days.rem_euclid(DAYS_PER_400_YEARS);
    let year = (day - day / 1460 + day / 36524 - day / (DAYS_PER_400_YEARS - 1)) / 365;
    let ordinal = day - (365 * year + year / 4 - year / 100);
    let march_month = (5 * ordinal + 2) / 153;
    let date = ordinal - (153 * march_month + 2) / 5 + 1;
    let month = (march_month + 2) % 12;
    let clock = ms.rem_euclid(MS_PER_DAY);
    [
        400 * cycle + year + i64::from(month < 2),
        month,
        date,
        clock / 3_600_000,
        clock / 60_000 % 60,
        clock / 1000 % 60,
        clock % 1000,
    ]
}

pub(super) fn make([year, month, date, hour, minute, second, ms]: [i64; 7]) -> f64 {
    let month = i128::from(month) - 2;
    let year = i128::from(year) + month.div_euclid(12);
    let mut days = year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    days += (153 * month.rem_euclid(12) + 2) / 5 + i128::from(date) - 1 - i128::from(DAYS_TO_EPOCH);
    let minutes = (days * 24 + i128::from(hour)) * 60 + i128::from(minute);
    (((minutes * 60 + i128::from(second)) * 1000) + i128::from(ms)) as f64
}

pub(super) fn universal(wall: f64) -> Result<f64, String> {
    if !wall.is_finite() || wall.abs() > LIMIT + MS_PER_DAY as f64 {
        return Ok(f64::NAN);
    }
    Ok(clip(wall - f64::from(locale::offset(wall, true)?)))
}

pub(super) fn display(ms: i64, id: u32) -> Result<String, String> {
    let utc = matches!(
        id,
        js::DATE_PROTO_TO_ISO_STRING | js::DATE_PROTO_TO_UTC_STRING
    );
    let offset = if utc {
        0
    } else {
        locale::offset(ms as f64, false)?
    };
    let local = ms + i64::from(offset);
    let [y, m, d, h, min, s, ms] = parts(local);
    if id == js::DATE_PROTO_TO_ISO_STRING {
        let year = if (0..10000).contains(&y) {
            format!("{y:04}")
        } else {
            format!("{y:+07}")
        };
        return Ok(format!(
            "{year}-{:02}-{d:02}T{h:02}:{min:02}:{s:02}.{ms:03}Z",
            m + 1
        ));
    }
    let weekday = DAYS[(local.div_euclid(MS_PER_DAY) + 4).rem_euclid(7) as usize];
    let month = MONTHS[m as usize];
    let year = if y < 0 {
        format!("-{:04}", -y)
    } else {
        format!("{y:04}")
    };
    if utc {
        return Ok(format!(
            "{weekday}, {d:02} {month} {year} {h:02}:{min:02}:{s:02} GMT"
        ));
    }
    let date = format!("{weekday} {month} {d:02} {year}");
    let sign = if offset < 0 { '-' } else { '+' };
    let minutes = offset.abs() / 60_000;
    let time = format!(
        "{h:02}:{min:02}:{s:02} GMT{sign}{:02}{:02}",
        minutes / 60,
        minutes % 60
    );
    Ok(match id {
        js::DATE_PROTO_TO_DATE_STRING => date,
        js::DATE_PROTO_TO_TIME_STRING => time,
        _ => format!("{date} {time}"),
    })
}

fn zone(text: &str) -> Option<i64> {
    if matches!(text, "Z" | "z" | "GMT" | "UTC") {
        return Some(0);
    }
    let text = text.strip_prefix("GMT").unwrap_or(text);
    let sign = match text.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let hours = text.get(1..3)?;
    let rest = text.get(3..)?;
    let minutes = rest.strip_prefix(':').unwrap_or(rest);
    if minutes.len() != 2
        || !hours
            .bytes()
            .chain(minutes.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let h: i64 = hours.parse().ok()?;
    let m: i64 = minutes.parse().ok()?;
    (h < 24 && m < 60).then_some(sign * (h * 60 + m) * 60_000)
}

fn parse_fields(text: &str) -> Option<([i64; 7], Option<i64>)> {
    static ISO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^([0-9]{4}|[+-][0-9]{6})(?:-([0-9]{2})(?:-([0-9]{2}))?)?",
            r"(?:[Tt ]([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.([0-9]+))?)?",
            r"([Zz]|[+-][0-9]{2}:?[0-9]{2})?|[Zz])?$"
        ))
        .unwrap()
    });
    if let Some(fields) = ISO.captures(text) {
        if &fields[1] == "-000000" {
            return None;
        }
        let field = |i, default| {
            fields
                .get(i)
                .map_or(Some(default), |v| v.as_str().parse::<i64>().ok())
        };
        let mut ms = 0;
        let hour = field(4, 0)?;
        if let Some(digits) = fields.get(7) {
            if hour == 24 && digits.as_str().bytes().any(|b| b != b'0') {
                return None;
            }
            for (unit, b) in [100, 10, 1].into_iter().zip(digits.as_str().bytes()) {
                ms += i64::from(b - b'0') * unit;
            }
        }
        let offset = match fields.get(8) {
            Some(v) => Some(zone(v.as_str())?),
            None if fields.get(4).is_none() => Some(0),
            None => None,
        };
        return Some((
            [
                field(1, 0)?,
                field(2, 1)? - 1,
                field(3, 1)?,
                hour,
                field(5, 0)?,
                field(6, 0)?,
                ms,
            ],
            offset,
        ));
    }
    let text = if let Some((date, label)) = text.split_once(" (") {
        label.strip_suffix(')')?;
        date
    } else {
        text
    };
    let mut fields = text.split_ascii_whitespace();
    let first = fields.next()?;
    let a = if DAYS.contains(&first.trim_end_matches(',')) {
        fields.next()?
    } else {
        first
    };
    let b = fields.next()?;
    let (month, day) = if a.parse::<i64>().is_ok() {
        (b, a)
    } else {
        (a, b)
    };
    let month = MONTHS.iter().position(|&s| s == month)? as i64;
    let year = fields.next()?.parse().ok()?;
    let day = day.parse().ok()?;
    let Some(time) = fields.next() else {
        return Some(([year, month, day, 0, 0, 0, 0], None));
    };
    let mut clock = time.split(':');
    let hour = clock.next()?.parse().ok()?;
    let minute = clock.next()?.parse().ok()?;
    let second = clock.next().unwrap_or("0").parse().ok()?;
    let offset = match fields.next() {
        Some(text) => Some(zone(text)?),
        None => None,
    };
    if fields.next().is_some() || clock.next().is_some() {
        return None;
    }
    Some(([year, month, day, hour, minute, second, 0], offset))
}

pub(super) fn parse(text: &str) -> Result<f64, String> {
    let Some((parts, offset)) = parse_fields(text.trim()) else {
        return Ok(f64::NAN);
    };
    let [_, m, d, h, min, s, ms] = parts;
    if !(0..12).contains(&m)
        || !(1..=31).contains(&d)
        || !(0..=24).contains(&h)
        || !(0..60).contains(&min)
        || !(0..60).contains(&s)
        || (h == 24 && (min != 0 || s != 0 || ms != 0))
    {
        return Ok(f64::NAN);
    }
    let wall = make(parts);
    match offset {
        Some(shift) => Ok(clip(wall - shift as f64)),
        None => universal(wall),
    }
}

#[test]
fn each_day_of_a_gregorian_cycle_round_trips_across_year_zero() {
    for day in -DAYS_PER_400_YEARS / 2..=DAYS_PER_400_YEARS / 2 {
        let ms = (day - DAYS_TO_EPOCH) * MS_PER_DAY;
        assert_eq!(make(parts(ms)), ms as f64);
    }
}
