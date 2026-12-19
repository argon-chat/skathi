pub fn parse(s: Option<&str>) -> Option<f64> {
    let s = s?;
    let unsigned = s.strip_prefix('-').unwrap_or(s);
    let mut parts = unsigned.split(['e', 'E']);
    let mantissa = parts.next()?;
    if let Some(exponent) = parts.next() {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        if digits.is_empty()
            || !digits.bytes().all(|b| b.is_ascii_digit())
            || parts.next().is_some()
        {
            return None;
        }
    }
    let valid = if let Some((whole, fraction)) = mantissa.split_once('.') {
        whole.bytes().all(|b| b.is_ascii_digit())
            && !fraction.is_empty()
            && fraction.bytes().all(|b| b.is_ascii_digit())
    } else {
        !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit())
    };
    if !valid {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

#[derive(Clone, Copy, Debug)]
pub struct NumberField {
    min: Option<f64>,
    max: Option<f64>,
    step: Option<f64>,
}

impl NumberField {
    pub fn new(min: Option<&str>, max: Option<&str>, step: Option<&str>) -> Self {
        Self {
            min: parse(min),
            max: parse(max),
            step: if step.is_some_and(|s| s.eq_ignore_ascii_case("any")) {
                None
            } else {
                Some(parse(step).filter(|v| *v > 0.).unwrap_or(1.))
            },
        }
    }

    pub fn step(self, text: &str, count: i32) -> Option<String> {
        let step = self.step?;
        let base = self.min.unwrap_or(0.);
        let value = parse(Some(text)).unwrap_or(0.);
        let position = (value - base) / step;
        let index = if count > 0 {
            (position + 1e-10).floor()
        } else if count < 0 {
            (position - 1e-10).ceil()
        } else {
            return Some(text.into());
        };
        let mut next = index + f64::from(count);
        if self.min.is_some() {
            next = next.max(0.);
        }
        if let Some(max) = self.max {
            if max < base && self.min.is_some() {
                return Some(text.into());
            }
            next = next.min(((max - base) / step + 1e-10).floor());
        }
        let result = base + next * step;
        if !result.is_finite() {
            return Some(text.into());
        }
        let rounded = format!("{result:.14e}").parse::<f64>().ok()?;
        if (count > 0 && rounded < value || count < 0 && rounded > value)
            && parse(Some(text)).is_some()
        {
            return Some(text.into());
        }
        Some(rounded.to_string())
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct PartialNumber {
    digits: bool,
    decimal: bool,
    exponent: bool,
    sign_allowed: bool,
}

impl PartialNumber {
    fn push(mut self, b: u8) -> Option<Self> {
        match b {
            b'0'..=b'9' => self.digits = true,
            b'+' | b'-' if self.sign_allowed => (),
            b'.' if !self.decimal && !self.exponent => self.decimal = true,
            b'e' | b'E' if self.digits && !self.exponent => {
                self.exponent = true;
                self.sign_allowed = true;
                return Some(self);
            }
            _ => return None,
        }
        self.sign_allowed = false;
        Some(self)
    }
}

pub(super) fn filter(prefix: &str, input: &str, suffix: &str) -> String {
    let start = PartialNumber {
        sign_allowed: true,
        ..Default::default()
    };
    let Some(mut state) = prefix.bytes().try_fold(start, PartialNumber::push) else {
        return String::new();
    };
    let mut result = String::new();
    let decimal_comma = !input.contains('.') && input.matches(',').count() == 1;
    let mut checked = None;
    for byte in input.bytes() {
        let byte = if decimal_comma && byte == b',' {
            b'.'
        } else {
            byte
        };
        let Some(next) = state.push(byte) else {
            continue;
        };
        if checked.is_none_or(|(last, _)| last != next) {
            checked = Some((
                next,
                suffix.bytes().try_fold(next, PartialNumber::push).is_some(),
            ));
        }
        if checked.is_some_and(|(_, valid)| valid) {
            result.push(char::from(byte));
            state = next;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paste_respects_the_text_around_the_selection() {
        assert_eq!(filter("", "abc-1,2.3e-+4x", ""), "-12.3e-4");
        assert_eq!(filter("", "1,234.5", ""), "1234.5");
        assert_eq!(filter("", "1,234,567", ""), "1234567");
        assert_eq!(filter("", "-1,23", ""), "-1.23");
        assert_eq!(filter("1.", "2.,3", "4e5"), "23");
        assert_eq!(filter("-", "-x5", ""), "5");
        assert_eq!(parse(Some("2e-")), None);
    }
    #[test]
    fn fractional_steps_snap_in_the_requested_direction_and_clamp() {
        let field = NumberField::new(Some("-1"), Some("1"), Some("0.1"));
        assert_eq!(field.step("2", 1).as_deref(), Some("2"));
        assert_eq!(field.step("-2", -1).as_deref(), Some("-2"));
        assert_eq!(field.step("0.25", 1).as_deref(), Some("0.3"));
        assert_eq!(field.step("0.25", -1).as_deref(), Some("0.2"));
        assert_eq!(field.step("0.9", 3).as_deref(), Some("1"));
        assert_eq!(field.step("-0.9", -3).as_deref(), Some("-1"));
    }
}
