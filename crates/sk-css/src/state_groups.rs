//! Normalize forgiving lists before indexing, keeping the specificity of each unsplit selector.

use super::{element, ladder_state, Selector};
use lightningcss::selector::PseudoClass;
use parcel_selectors::parser::{Combinator, Component};

type Part<'i> = Component<'i, element::Impl>;

fn rebuild<'i>(parts: &[Part<'i>]) -> Selector<'i> {
    let mut parse = Vec::with_capacity(parts.len());
    let mut end = parts.len();
    for (i, c) in parts.iter().enumerate().rev() {
        if matches!(c, Component::Combinator(_)) {
            parse.extend_from_slice(&parts[i + 1..end]);
            parse.push(c.clone());
            end = i;
        }
    }
    parse.extend_from_slice(&parts[..end]);
    Selector::from(parse)
}

// Discard invalid alternatives before computing the specificity of a forgiving list.
pub(super) fn forgive<'i>(
    mut sel: Selector<'i>,
    diagnostics: Option<&mut Vec<String>>,
) -> Selector<'i> {
    let mut diagnostics = diagnostics;
    let mut changed = false;
    for c in sel.iter_mut_raw_match_order() {
        let forgiving = matches!(c, Component::Where(_) | Component::Is(_));
        if let Component::Where(list) | Component::Is(list) | Component::Negation(list) = c {
            let args = std::mem::take(list)
                .into_vec()
                .into_iter()
                .filter_map(|s| {
                    let s = forgive(s, diagnostics.as_deref_mut());
                    let valid = !forgiving
                        || match diagnostics.as_deref_mut() {
                            Some(out) => super::audit_live_selector(&s, out),
                            // Lightning CSS preserves unknown pseudo-classes as custom tokens.
                            None => !s.iter_raw_match_order().any(|c| {
                                matches!(c,
                            Component::NonTSPseudoClass(PseudoClass::Custom { name })
                                if !crate::has::is_marker(name.as_ref()))
                            }),
                        };
                    valid.then_some(s)
                })
                .collect::<Vec<_>>();
            if args.is_empty() && forgiving {
                *c = Component::Negation(
                    vec![Selector::from(Component::ExplicitUniversalType)].into(),
                );
            } else {
                *list = args.into_boxed_slice();
            }
            changed = true;
        }
    }
    if changed {
        rebuild(sel.iter_raw_match_order().as_slice())
    } else {
        sel
    }
}

const NESTING_LIMIT: &str = "Nested selector expansion exceeds 4096 components or 64 levels. Simplify the parent list or use fewer nesting selectors.";

pub(super) fn bind_parents<'i>(
    selectors: &mut [Selector<'i>],
    parents: &[Selector<'i>],
) -> Result<(), &'static str> {
    fn count(list: &[Selector], parent: usize, depth: u32) -> Result<usize, &'static str> {
        if depth > 64 {
            return Err(NESTING_LIMIT);
        }
        let mut total = 0;
        for sel in list {
            for c in sel.iter_raw_match_order() {
                total += 1 + match c {
                    Component::Nesting => parent,
                    Component::Where(l) | Component::Is(l) | Component::Negation(l) => {
                        count(l, parent, depth + 1)?
                    }
                    _ => 0,
                };
                if total > 4096 {
                    return Err(NESTING_LIMIT);
                }
            }
        }
        Ok(total)
    }
    count(selectors, count(parents, 0, 0)?, 0)?;
    for sel in selectors {
        *sel = bind_parent(sel.clone(), parents);
    }
    Ok(())
}

fn bind_parent<'i>(mut sel: Selector<'i>, parents: &[Selector<'i>]) -> Selector<'i> {
    for c in sel.iter_mut_raw_match_order() {
        match c {
            Component::Nesting => *c = Component::Is(parents.to_vec().into()),
            Component::Where(list) | Component::Is(list) | Component::Negation(list) => {
                for arg in list.iter_mut() {
                    *arg = bind_parent(arg.clone(), parents);
                }
            }
            _ => {}
        }
    }
    rebuild(sel.iter_raw_match_order().as_slice())
}

pub(super) fn unwrap<'i>(sel: Selector<'i>) -> Selector<'i> {
    if !sel
        .iter_raw_match_order()
        .any(|c| matches!(c,Component::Where(l)|Component::Is(l) if l.len()==1))
    {
        return sel;
    }
    let raw = sel.iter_raw_match_order().as_slice();
    let mut out = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        let end = raw[at..]
            .iter()
            .position(|c| matches!(c, Component::Combinator(_)))
            .map_or(raw.len(), |i| at + i);
        let mut prefix = None;
        for c in &raw[at..end] {
            if let Component::Where(list) | Component::Is(list) = c {
                if let [argument] = list.as_ref() {
                    let inner = unwrap(argument.clone());
                    let parts = inner.iter_raw_match_order().as_slice();
                    if (end - at == 1
                        && (end == raw.len()
                            || !parts.iter().any(|c| matches!(c, Component::Combinator(_)))))
                        || parts.iter().all(|c| {
                            matches!(
                                c,
                                Component::Class(_)
                                    | Component::ID(_)
                                    | Component::NonTSPseudoClass(_)
                            )
                        })
                    {
                        out.extend_from_slice(parts);
                        continue;
                    }
                    // X:is(A *) can move A outside only at the left edge of the selector.
                    if end == raw.len()
                        && prefix.is_none()
                        && matches!(
                            parts,
                            [
                                Component::ExplicitUniversalType,
                                Component::Combinator(_),
                                ..
                            ]
                        )
                    {
                        prefix = Some(parts[1..].to_vec());
                        continue;
                    }
                }
            }
            out.push(c.clone());
        }
        out.extend(prefix.into_iter().flatten());
        if let Some(c) = raw.get(end) {
            out.push(c.clone());
        }
        at = end + 1;
    }
    rebuild(&out)
}

// With one ~ between two compounds the last peer inspected on success is
// the only one whose current states are needed to keep the selector true.
pub(super) fn single_peer(sel: &Selector<'_>) -> bool {
    fn compound(sel: &Selector<'_>) -> bool {
        sel.iter_raw_match_order().all(|c| match c {
            Component::Combinator(_) => false,
            Component::Negation(list)
            | Component::Is(list)
            | Component::Where(list)
            | Component::Any(_, list) => list.iter().all(compound),
            _ => true,
        })
    }
    let mut peer = false;
    for part in sel.iter_raw_match_order() {
        match part {
            Component::Combinator(Combinator::LaterSibling) if !peer => peer = true,
            Component::Combinator(Combinator::PseudoElement) => {}
            Component::Combinator(_) => return false,
            Component::Negation(list)
            | Component::Is(list)
            | Component::Where(list)
            | Component::Any(_, list)
                if !list.iter().all(compound) =>
            {
                return false
            }
            _ => {}
        }
    }
    peer
}

pub(super) fn live(sel: &Selector<'_>) -> bool {
    fn scan(sel: &Selector<'_>, mut sibling: bool, nested: bool) -> bool {
        sel.iter_raw_match_order().any(|c| match c {
            Component::Combinator(Combinator::NextSibling | Combinator::LaterSibling) => {
                sibling = true;
                false
            }
            Component::NonTSPseudoClass(pc) => {
                ((sibling || nested) && ladder_state(pc) != 0)
                    || (sibling
                        && matches!(
                            pc,
                            PseudoClass::Checked | PseudoClass::Disabled | PseudoClass::Enabled
                        ))
            }
            Component::Negation(l)
            | Component::Is(l)
            | Component::Where(l)
            | Component::Any(_, l) => l.iter().any(|s| scan(s, sibling, true)),
            _ => false,
        })
    }
    scan(sel, false, false)
}

const GROUPS: [&str; 6] = ["is", "where", "matches", "any", "-webkit-any", "-moz-any"];
const STATES: [&str; 5] = ["hover", "active", "focus", "focus-visible", "focus-within"];
const MAX_VARIANTS: usize = 64;

// Lightning CSS prints each :lang() argument as an identifier, losing the empty string
// when :has() or a state group reparses the selector.
pub(crate) fn quote_empty_languages(text: String) -> String {
    if !text.contains(":lang(") {
        return text;
    }
    let b = text.as_bytes();
    let mut out = String::new();
    let (mut i, mut from, mut arg) = (0, 0, None);
    while i < b.len() {
        match (b[i], arg) {
            (b'"' | b'\'', _) => i = skip_string(b, i),
            (b'\\', _) => i += 2,
            (b':', None) if b[i..].starts_with(b":lang(") => {
                i += ":lang(".len();
                arg = Some(i);
            }
            (b',' | b')', Some(start)) => {
                if text[start..i].trim().is_empty() {
                    out.push_str(&text[from..i]);
                    out.push_str("\"\"");
                    from = i;
                }
                arg = (b[i] == b',').then_some(i + 1);
                i += 1;
            }
            _ => i += 1,
        }
    }
    if from == 0 {
        return text;
    }
    out.push_str(&text[from..]);
    out
}

/// The selectors `text` splits into, or `None` when no group holds a state.
pub(crate) fn expand(text: &str) -> Option<Vec<String>> {
    let mut done = Vec::new();
    let mut work = vec![text.to_owned()];
    let mut split = false;
    while let Some(sel) = work.pop() {
        match split_first(&sel) {
            Some(parts) => {
                split = true;
                if done.len() + work.len() + parts.len() > MAX_VARIANTS {
                    return None;
                }
                work.extend(parts);
            }
            None => done.push(sel),
        }
    }
    split.then(|| {
        done.reverse();
        done
    })
}

/// Splits the first group with two or more arguments, one of which holds a state.
fn split_first(text: &str) -> Option<Vec<String>> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => i = skip_string(b, i),
            b'[' => i = skip_to(b, i, b'[', b']'),
            b':' => {
                let start = i + 1;
                let end = ident_end(b, start);
                let name = &text[start..end];
                if b.get(end) != Some(&b'(') {
                    i = end.max(i + 1);
                    continue;
                }
                let close = skip_to(b, end, b'(', b')');
                if !GROUPS.iter().any(|g| g.eq_ignore_ascii_case(name)) {
                    i = close;
                    continue;
                }
                let inner = &text[end + 1..close - 1];
                let args = top_level_args(inner);
                if args.len() > 1 && args.iter().any(|a| holds_state(a)) {
                    let (head, tail) = (&text[..end + 1], &text[close - 1..]);
                    return Some(
                        args.iter()
                            .map(|a| format!("{head}{}{tail}", a.trim()))
                            .collect(),
                    );
                }
                i = end + 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// Whether `text` names a state outside `:not()`.
fn holds_state(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => i = skip_string(b, i),
            b'[' => i = skip_to(b, i, b'[', b']'),
            b':' => {
                let start = i + 1;
                let end = ident_end(b, start);
                let name = &text[start..end];
                if b.get(end) == Some(&b'(') && name.eq_ignore_ascii_case("not") {
                    i = skip_to(b, end, b'(', b')');
                    continue;
                }
                if b.get(end) != Some(&b'(') && STATES.iter().any(|s| s.eq_ignore_ascii_case(name))
                {
                    return true;
                }
                i = end.max(i + 1);
            }
            _ => i += 1,
        }
    }
    false
}

fn top_level_args(inner: &str) -> Vec<&str> {
    let b = inner.as_bytes();
    let (mut args, mut from, mut i) = (Vec::new(), 0, 0);
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => i = skip_string(b, i),
            b'[' => i = skip_to(b, i, b'[', b']'),
            b'(' => i = skip_to(b, i, b'(', b')'),
            b',' => {
                args.push(&inner[from..i]);
                i += 1;
                from = i;
            }
            _ => i += 1,
        }
    }
    args.push(&inner[from..]);
    args
}

fn ident_end(b: &[u8], mut i: usize) -> usize {
    while i < b.len()
        && (b[i].is_ascii_alphanumeric() || b[i] == b'-' || b[i] == b'_' || b[i] >= 0x80)
    {
        i += 1;
    }
    i
}

/// The index past the bracket that closes the one at `open`.
fn skip_to(b: &[u8], open: usize, l: u8, r: u8) -> usize {
    let (mut depth, mut i) = (0usize, open);
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                i = skip_string(b, i);
                continue;
            }
            c if c == l => depth += 1,
            c if c == r => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

fn skip_string(b: &[u8], open: usize) -> usize {
    let q = b[open];
    let mut i = open + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            c if c == q => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

#[cfg(test)]
mod tests {
    use super::expand;

    #[test]
    fn a_group_with_a_state_splits_per_argument() {
        assert_eq!(
            expand(":where(button:hover, input[type=\"a,b\"])").unwrap(),
            [":where(button:hover)", ":where(input[type=\"a,b\"])"]
        );
        assert_eq!(
            expand("a:is(:hover, :focus-visible) b").unwrap(),
            ["a:is(:hover) b", "a:is(:focus-visible) b"]
        );
    }

    #[test]
    fn groups_without_a_state_and_negated_states_stay_whole() {
        assert_eq!(expand(":where(a, b):hover"), None);
        assert_eq!(expand(":is(a:not(:hover), b)"), None);
        assert_eq!(expand(":where(a:active-view-transition, b)"), None);
    }
}
