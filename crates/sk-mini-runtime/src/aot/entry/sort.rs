use super::{numbers, Calls, UNDEF};
use redjs::webapi::util::dec_f64;
use std::cmp::Ordering;

fn text(c: &mut Calls<'_>, value: u64) -> Result<Vec<u16>, String> {
    let v = numbers::primitive(c, value, "string")?;
    c.primitive_units(v)
}
fn compare(
    c: &mut Calls<'_>,
    a: u64,
    b: u64,
    comparator: u64,
    numeric: bool,
) -> Result<Ordering, String> {
    if a == UNDEF || b == UNDEF {
        return Ok((a == UNDEF).cmp(&(b == UNDEF)));
    }
    if comparator != UNDEF {
        let result = c.host_call(comparator, UNDEF, &[a, b])?;
        return Ok(numbers::coerce(c, result)?
            .partial_cmp(&0.)
            .unwrap_or(Ordering::Equal));
    }
    if numeric {
        if let Some(x) = super::bigint::get(c, a)
            && let Some(y) = super::bigint::get(c, b)
        {
            return Ok(x.cmp(&y));
        }
        let x = dec_f64(a).ok_or("Expected a numeric typed array element.")?;
        let y = dec_f64(b).ok_or("Expected a numeric typed array element.")?;
        return Ok(if x.is_nan() || y.is_nan() {
            x.is_nan().cmp(&y.is_nan())
        } else {
            x.total_cmp(&y)
        });
    }
    Ok(text(c, a)?.cmp(&text(c, b)?))
}

pub(super) fn stable(
    c: &mut Calls<'_>,
    items: &mut [u64],
    comparator: u64,
    numeric: bool,
) -> Result<(), String> {
    if comparator != UNDEF && !c.callable(comparator) {
        return Err("The sort comparison function must be callable or undefined.".into());
    }
    // JS comparators can throw or give inconsistent answers. Rust's sort_by requires a total order.
    let mut scratch = vec![0; items.len()];
    let mut width = 1;
    while width < items.len() {
        for pair in items.chunks_mut(2 * width) {
            if pair.len() <= width {
                continue;
            }
            let (mut left, mut right) = pair.split_at(width);
            let out = &mut scratch[..pair.len()];
            for slot in out.iter_mut() {
                if right.is_empty()
                    || (!left.is_empty()
                        && compare(c, left[0], right[0], comparator, numeric)? != Ordering::Greater)
                {
                    *slot = left[0];
                    left = &left[1..];
                } else {
                    *slot = right[0];
                    right = &right[1..];
                }
            }
            pair.copy_from_slice(out);
        }
        width *= 2;
    }
    Ok(())
}
