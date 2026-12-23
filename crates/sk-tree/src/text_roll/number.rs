//! Which character of a changed text stands for which character of the old one, digits by place
//! value.

use std::cmp::Ordering;
use std::ops::Range;

/// A character of the new text.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub range: Range<usize>,
    /// The character of the old text whose place it takes, by its index among the characters.
    pub from: Option<usize>,
    pub same: bool,
    pub up: bool,
}

/// A character of the old text that has no place in the new one.
#[derive(Clone, Debug, PartialEq)]
pub struct Gone {
    pub index: usize,
    pub up: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub shown: Vec<Shown>,
    pub gone: Vec<Gone>,
}

/// The decimal zeros of the scripts with their own digits, sorted.
const ZEROS: &[u32] = &[
    0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66,
    0xDE6, 0xE50, 0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90,
    0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
    0x104A0, 0x11066, 0x1E950,
];

fn digit(c: char) -> Option<u8> {
    if c.is_ascii() {
        return c.to_digit(10).map(|d| d as u8);
    }
    let c = c as u32;
    let at = ZEROS.partition_point(|&zero| zero <= c).checked_sub(1)?;
    let value = c - ZEROS[at];
    (value < 10).then_some(value as u8)
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '\u{2009}')
}

fn groups_only(c: char) -> bool {
    is_space(c) || matches!(c, '\'' | '\u{2019}' | '\u{66c}')
}

fn is_minus(c: char) -> bool {
    matches!(c, '-' | '\u{2212}' | '\u{2010}' | '\u{2011}')
}

/// Where a character of a number stands. Fields of a time count from the right, places of an
/// integer from its last digit, those of a fraction from the decimal mark.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Key {
    Integer(usize, usize),
    Fraction(usize, usize),
    /// The separator left of this many integer digits.
    Group(usize, usize),
    Decimal(usize),
    Colon(usize),
}

#[derive(Debug, Default)]
struct Field {
    integer: Vec<u8>,
    fraction: Vec<u8>,
}

#[derive(Debug)]
struct Number {
    chars: Range<usize>,
    keys: Vec<Key>,
    fields: Vec<Field>,
    negative: bool,
    scale: i32,
}

/// The numbers of `chars`. `comma` tells that the language writes the decimal mark as a comma.
fn numbers(chars: &[char], comma: bool) -> Vec<Number> {
    let mut out: Vec<Number> = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if digit(chars[at]).is_none() {
            at += 1;
            continue;
        }
        let start = at;
        let mut spans: Vec<Range<usize>> = Vec::new();
        loop {
            let end = field_end(chars, at);
            spans.push(at..end);
            at = end;
            let colon = chars.get(at) == Some(&':');
            if colon && chars.get(at + 1).copied().and_then(digit).is_some() {
                at += 1;
            } else {
                break;
            }
        }
        let mut keys = Vec::new();
        let mut fields = Vec::new();
        let count = spans.len();
        for (i, span) in spans.into_iter().enumerate() {
            let from_right = count - 1 - i;
            if i > 0 {
                keys.push(Key::Colon(from_right));
            }
            let (field, more) = read_field(&chars[span], from_right, comma);
            keys.extend(more);
            fields.push(field);
        }
        out.push(Number {
            chars: start..at,
            keys,
            fields,
            negative: is_negative(chars, start),
            scale: scale(chars, at),
        });
    }
    out
}

/// The end of the digits and separators that start at `at`.
fn field_end(chars: &[char], at: usize) -> usize {
    let run = |from: usize| {
        let digits = chars[from..].iter().take_while(|c| digit(**c).is_some());
        digits.count()
    };
    let mut end = at + run(at);
    let mut first = end - at;
    let mut marks: Vec<char> = Vec::new();
    while let Some(&mark) = chars.get(end) {
        let digits = run(end + 1);
        let taken = if digits == 0 {
            false
        } else if groups_only(mark) {
            // "3 120" is one number, "3 12" is two.
            digits == 3 && first <= 3 && marks.iter().all(|m| *m == mark)
        } else if matches!(mark, '.' | ',' | '\u{66b}') {
            // A repeated decimal mark is a version or a date.
            let repeats = marks.last() == Some(&mark);
            !repeats || (digits == 3 && first <= 3)
        } else {
            false
        };
        if !taken {
            break;
        }
        marks.push(mark);
        end += 1 + digits;
        first = first.min(3);
        if matches!(mark, '.' | ',' | '\u{66b}') && digits != 3 {
            break;
        }
    }
    end
}

fn read_field(chars: &[char], field: usize, comma: bool) -> (Field, Vec<Key>) {
    let marks: Vec<(usize, char)> = chars
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, c)| digit(*c).is_none())
        .collect();
    let decimal = marks.last().and_then(|&(at, mark)| {
        let alone = marks.iter().filter(|(_, m)| *m == mark).count() == 1;
        let after = chars.len() - at - 1;
        let before = at;
        let is = match mark {
            _ if groups_only(mark) || !alone => false,
            '\u{66b}' => true,
            _ if marks.len() > 1 || after != 3 || before > 3 || chars[0] == '0' => true,
            // "1,234" and "1.234" read as the language writes them.
            mark => (mark == ',') == comma,
        };
        is.then_some(at)
    });
    let integer_digits = chars[..decimal.unwrap_or(chars.len())]
        .iter()
        .filter(|c| digit(**c).is_some())
        .count();
    let mut out = Field::default();
    let mut keys = Vec::with_capacity(chars.len());
    for (at, &c) in chars.iter().enumerate() {
        keys.push(match digit(c) {
            Some(value) if decimal.is_none_or(|decimal| at < decimal) => {
                out.integer.push(value);
                Key::Integer(field, integer_digits - out.integer.len())
            }
            Some(value) => {
                out.fraction.push(value);
                Key::Fraction(field, out.fraction.len() - 1)
            }
            None if Some(at) == decimal => Key::Decimal(field),
            None => Key::Group(field, integer_digits - out.integer.len()),
        });
    }
    (out, keys)
}

/// Whether a minus stands before the number, or before its currency.
fn is_negative(chars: &[char], start: usize) -> bool {
    let before = &chars[..start];
    let mut at = before.len();
    while at > 0 && !before[at - 1].is_alphanumeric() && !is_minus(before[at - 1]) {
        at -= 1;
    }
    at > 0 && is_minus(before[at - 1]) && !(at > 1 && before[at - 2].is_alphanumeric())
}

/// The power of ten of a unit such as `K`, `M` or `GB` behind the number.
fn scale(chars: &[char], end: usize) -> i32 {
    let rest = &chars[end..];
    let rest = &rest[rest.iter().take_while(|c| is_space(**c)).count()..];
    let word: String = rest
        .iter()
        .take_while(|c| c.is_alphabetic())
        .take(4)
        .collect();
    let power = match word.trim_end_matches("ps").trim_end_matches("/s") {
        "k" | "K" | "kB" | "KB" | "KiB" => 1,
        "M" | "MB" | "MiB" => 2,
        "B" | "G" | "GB" | "GiB" => 3,
        "T" | "TB" | "TiB" => 4,
        _ => 0,
    };
    power * 3
}

impl Number {
    fn magnitude(&self) -> f64 {
        let field = |field: &Field| {
            let whole = field
                .integer
                .iter()
                .fold(0., |v, d| v * 10. + f64::from(*d));
            let part = field
                .fraction
                .iter()
                .rev()
                .fold(0., |v, d| (v + f64::from(*d)) / 10.);
            whole + part
        };
        let value = self.fields.iter().fold(0., |v, f| v * 60. + field(f));
        value * 10f64.powi(self.scale)
    }

    fn cmp(&self, other: &Number) -> Ordering {
        let signed = |n: &Number| {
            if n.negative {
                -n.magnitude()
            } else {
                n.magnitude()
            }
        };
        let by_value = signed(self).total_cmp(&signed(other));
        if self.scale != other.scale || self.negative != other.negative {
            return by_value;
        }
        // More digits than an `f64` holds.
        let digits = |n: &Number| -> Vec<u8> {
            let all = n.fields.iter().flat_map(|f| &f.integer);
            all.copied().skip_while(|d| *d == 0).collect()
        };
        if self.fields.len() == 1 && other.fields.len() == 1 {
            let (a, b) = (digits(self), digits(other));
            let order = (a.len().cmp(&b.len()))
                .then_with(|| a.cmp(&b))
                .then_with(|| self.fields[0].fraction.cmp(&other.fields[0].fraction));
            return if self.negative {
                order.reverse()
            } else {
                order
            };
        }
        by_value
    }
}

/// The characters two texts between numbers share at their start and at their end, or `None` when
/// they are different words.
fn literal(old: &[char], new: &[char]) -> Option<(usize, usize)> {
    let shorter = old.len().min(new.len());
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(shorter - prefix)
        .take_while(|(a, b)| a == b)
        .count();
    let shared = prefix + suffix;
    (shared == shorter || shared * 2 >= shorter || old.len().max(new.len()) <= 3)
        .then_some((prefix, suffix))
}

/// Matches the numbers of two texts, `None` when they do not hold as many numbers in the same
/// words, or nothing changed. `comma` tells whether the language writes the decimal mark as a
/// comma; without a language it is the reading that keeps more characters.
pub fn matched(old: &str, new: &str, comma: Option<bool>) -> Option<Match> {
    if old == new {
        return None;
    }
    if let Some(comma) = comma {
        return matched_as(old, new, comma);
    }
    let kept = |found: &Match| found.shown.iter().filter(|c| c.from.is_some()).count();
    let (point, comma) = (matched_as(old, new, false)?, matched_as(old, new, true)?);
    Some(if kept(&comma) > kept(&point) {
        comma
    } else {
        point
    })
}

fn matched_as(old: &str, new: &str, comma: bool) -> Option<Match> {
    let before: Vec<char> = old.chars().collect();
    let after: Vec<char> = new.chars().collect();
    let (a, b) = (numbers(&before, comma), numbers(&after, comma));
    if a.is_empty() || a.len() != b.len() {
        return None;
    }
    let mut from: Vec<Option<usize>> = vec![None; after.len()];
    let mut up_new = vec![true; after.len()];
    let mut up_old = vec![true; before.len()];
    let orders: Vec<Ordering> = a.iter().zip(&b).map(|(a, b)| b.cmp(a)).collect();
    let mut ends = (0, 0);
    for i in 0..=a.len() {
        let next = if i < a.len() {
            (a[i].chars.start, b[i].chars.start)
        } else {
            (before.len(), after.len())
        };
        let (x, y) = (ends.0..next.0, ends.1..next.1);
        let (prefix, suffix) = literal(&before[x.clone()], &after[y.clone()])?;
        for k in 0..prefix {
            from[y.start + k] = Some(x.start + k);
        }
        for k in 1..=suffix {
            from[y.end - k] = Some(x.end - k);
        }
        // A sign or a unit that comes or goes moves with its number.
        let owner = if i == a.len() || (i > 0 && orders[i] == Ordering::Equal) {
            i - 1
        } else {
            i
        };
        let up = orders[owner] != Ordering::Less;
        up_old[x].fill(up);
        up_new[y].fill(up);
        let (Some(p), Some(q)) = (a.get(i), b.get(i)) else {
            break;
        };
        let up = orders[i] != Ordering::Less;
        up_old[p.chars.clone()].fill(up);
        up_new[q.chars.clone()].fill(up);
        for (k, key) in q.keys.iter().enumerate() {
            let place = p.keys.iter().position(|other| other == key);
            from[q.chars.start + k] = place.map(|at| p.chars.start + at);
        }
        ends = (p.chars.end, q.chars.end);
    }
    let mut kept = vec![false; before.len()];
    for at in from.iter().flatten() {
        kept[*at] = true;
    }
    let shown = new
        .char_indices()
        .enumerate()
        .map(|(i, (at, c))| Shown {
            range: at..at + c.len_utf8(),
            same: from[i].is_some_and(|old| before[old] == c),
            from: from[i],
            up: up_new[i],
        })
        .collect();
    let gone = (0..before.len())
        .filter(|&i| !kept[i])
        .map(|index| Gone {
            index,
            up: up_old[index],
        })
        .collect();
    Some(Match { shown, gone })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The new text with the old character of each place under it (`_` for none), then what is
    /// gone, and the direction of the first change.
    fn show(old: &str, new: &str, comma: bool) -> Option<(String, String, char)> {
        let found = matched(old, new, Some(comma))?;
        let before: Vec<char> = old.chars().collect();
        let line = found
            .shown
            .iter()
            .map(|c| c.from.map_or('_', |at| before[at]))
            .collect();
        let gone = found.gone.iter().map(|g| before[g.index]).collect();
        let up = (found.shown.iter().find(|c| !c.same).map(|c| c.up))
            .or(found.gone.first().map(|g| g.up))
            .unwrap_or(true);
        Some((line, gone, if up { '^' } else { 'v' }))
    }

    #[test]
    fn digits_match_by_place() {
        for (old, new, line, gone, way) in [
            ("99", "100", "_99", "", '^'),
            ("100", "99", "00", "1", 'v'),
            ("$9.50", "$12.05", "$_9.50", "", '^'),
            ("999", "1,000", "__999", "", '^'),
            ("1,000", "10,000", "_1,000", "", '^'),
            ("12,345.6 km", "2,345.65 km", "2,345.6_ km", "1", 'v'),
            ("-5", "-3", "-5", "", '^'),
            ("3", "-1", "_3", "", 'v'),
            ("-$5.00", "$1.00", "$5.00", "-", '^'),
            ("95%", "100%", "_95%", "", '^'),
            (
                "99999999999999999998",
                "99999999999999999999",
                "99999999999999999998",
                "",
                '^',
            ),
            ("0.9", "1.25", "0.9_", "", '^'),
        ] {
            assert_eq!(
                show(old, new, false),
                Some((line.into(), gone.into(), way)),
                "{old} to {new}"
            );
        }
    }

    #[test]
    fn separators_follow_the_language() {
        assert_eq!(show("1.234", "12.345", true).unwrap().0, "_1.234");
        assert_eq!(show("1.234", "12.345", false).unwrap().0, "_1.234");
        assert_eq!(
            show("1.234", "1.24", false).unwrap(),
            ("1.23".into(), "4".into(), '^')
        );
        assert_eq!(show("1.234,50", "999,75", true).unwrap().0, "234,50");
        assert_eq!(show("1 234 567", "234 568", false).unwrap().1, "1 ");
        assert_eq!(
            show("9\u{a0}999 ₽", "10\u{a0}000 ₽", true).unwrap().0,
            "_9\u{a0}999 ₽"
        );
        assert_eq!(show("9'999", "10'000", false).unwrap().0, "_9'999");
        assert_eq!(show("1,23,456", "1,23,457", false).unwrap().1, "");
    }

    #[test]
    fn an_unknown_language_keeps_the_most_digits() {
        for (old, new) in [("999", "1,000"), ("999", "1.000")] {
            let found = matched(old, new, None).unwrap();
            assert_eq!(found.shown[2].from, Some(0), "{old} to {new}");
        }
    }

    #[test]
    fn times_match_field_by_field() {
        assert_eq!(
            show("09:59", "10:00", false).unwrap(),
            ("09:59".into(), "".into(), '^')
        );
        assert_eq!(
            show("59:59", "1:00:00", false).unwrap(),
            ("__59:59".into(), "".into(), '^')
        );
        assert_eq!(show("1:00", "0:59", false).unwrap().2, 'v');
        assert_eq!(show("0:09.9", "0:10.0", false).unwrap().0, "0:09.9");
    }

    #[test]
    fn every_number_of_a_text_moves_its_own_way() {
        let found = matched("3 of 12", "2 of 13", None).unwrap();
        let ways: Vec<bool> = found
            .shown
            .iter()
            .filter(|c| !c.same)
            .map(|c| c.up)
            .collect();
        assert_eq!(ways, [false, true]);
        assert_eq!(show("1 item", "2 items", false).unwrap().0, "1 item_");
        assert_eq!(show("999 KB", "1.2 MB", false).unwrap().2, '^');
        assert_eq!(show("v1.2.3", "v1.2.4", false).unwrap().0, "v1.2.3");
        assert_eq!(show("3-5", "3-6", false).unwrap().2, '^');
    }

    #[test]
    fn other_scripts_have_digits_too() {
        assert_eq!(show("٩٩", "١٠٠", false).unwrap().0, "_٩٩");
        assert_eq!(show("१,२३४", "१,२३५", false).unwrap().1, "");
        assert_eq!(
            show("٣٫٥", "٤٫٢٥", false).unwrap(),
            ("٣٫٥_".into(), "".into(), '^')
        );
    }

    #[test]
    fn texts_without_a_match_change_at_once() {
        for (old, new) in [
            ("5", "5"),
            ("Loading", "Done"),
            ("Loading 3", "Saved 3 files"),
            ("5 minutes", "1 hour 5 minutes"),
            ("", "5"),
            ("n/a", "12"),
        ] {
            assert_eq!(matched(old, new, None), None, "{old} to {new}");
        }
    }
}
