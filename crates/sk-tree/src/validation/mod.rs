mod api;
pub(crate) mod bubble;
mod range;
pub(crate) use api::{install, pattern_changed};

use crate::tree::{Kind, Tree};
use crate::{render, toggle};

#[derive(Default, Debug)]
struct Validity {
    missing: bool,
    ty: bool,
    pattern: bool,
    long: bool,
    short: bool,
    under: bool,
    over: bool,
    step: bool,
    bad: bool,
    custom: bool,
    ranged: bool,
    placeholder: bool,
    candidate: bool,
    user: bool,
}

impl Validity {
    fn valid(&self) -> bool {
        !(self.missing
            || self.ty
            || self.pattern
            || self.long
            || self.short
            || self.under
            || self.over
            || self.step
            || self.bad
            || self.custom)
    }

    fn message(&self, t: &Tree, id: u32) -> String {
        if !self.candidate || self.valid() {
            return String::new();
        }
        if self.custom {
            return t.prop(id, ":custom-error").unwrap_or("").into();
        }
        let key = if self.bad {
            "sk.form.number"
        } else if self.missing {
            "sk.form.required"
        } else if self.ty
            && t.prop(id, "type")
                .is_some_and(|s| s.eq_ignore_ascii_case("email"))
        {
            "sk.form.email"
        } else if self.ty {
            "sk.form.url"
        } else if self.pattern {
            "sk.form.pattern"
        } else if self.short || self.long {
            "sk.form.length"
        } else {
            "sk.form.range"
        };
        sk_locale::text(key)
    }
}

fn tag(t: &Tree, id: u32) -> &str {
    t.node(id).map_or("", |n| t.name(n.tag))
}

fn flag(t: &Tree, id: u32, name: &str) -> bool {
    t.prop(id, name).is_some()
}

fn ancestors(t: &Tree, id: u32) -> impl Iterator<Item = u32> + '_ {
    std::iter::successors(Some(id), move |&n| {
        t.node(n).map(|p| p.parent).filter(|&p| p != 0)
    })
    .skip(1)
}

fn root(t: &Tree, id: u32) -> u32 {
    ancestors(t, id).last().unwrap_or(id)
}

fn in_order(t: &Tree, root: u32) -> impl Iterator<Item = u32> + '_ {
    let mut stack = vec![root];
    std::iter::from_fn(move || {
        while let Some(id) = stack.pop() {
            if let Some(node) = t.node(id) {
                stack.extend(node.children.iter().rev());
                if node.kind == Kind::Element {
                    return Some(id);
                }
            }
        }
        None
    })
}

pub(super) fn form_owner(t: &Tree, id: u32) -> Option<u32> {
    if let Some(name) = t.prop(id, "form") {
        if name.is_empty() {
            return None;
        }
        return in_order(t, root(t, id))
            .find(|&n| t.prop(n, "id") == Some(name))
            .filter(|&n| tag(t, n) == "form");
    }
    ancestors(t, id).find(|&n| tag(t, n) == "form")
}

fn control(t: &Tree, id: u32) -> bool {
    matches!(
        tag(t, id),
        "input" | "textarea" | "select" | "button" | "output" | "fieldset"
    )
}

fn controls(t: &Tree, id: u32) -> impl Iterator<Item = u32> + '_ {
    let form = tag(t, id) == "form";
    in_order(t, if form { root(t, id) } else { id })
        .filter(move |&n| n != id && control(t, n) && (!form || form_owner(t, n) == Some(id)))
}

pub(super) fn radios(t: &Tree, id: u32) -> Vec<u32> {
    let Some(name) = t.prop(id, "name").filter(|s| !s.is_empty()) else {
        return vec![id];
    };
    let owner = form_owner(t, id);
    in_order(t, root(t, id))
        .filter(|&n| {
            t.prop(n, "name") == Some(name)
                && toggle::kind(t, n) == Some(toggle::Toggle::Radio)
                && form_owner(t, n) == owner
        })
        .collect()
}

fn select_missing(t: &Tree, id: u32) -> bool {
    let single = !flag(t, id, "multiple")
        && t.prop(id, "size")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(1)
            <= 1;
    let mut first = true;
    for option in in_order(t, id).filter(|&n| tag(t, n) == "option") {
        let placeholder = first
            && single
            && t.node(option).is_some_and(|n| n.parent == id)
            && t.prop(option, "value").map_or_else(
                || crate::select::option_text(t, option).is_empty(),
                str::is_empty,
            );
        if toggle::checked(t, option) && !placeholder {
            return false;
        }
        first = false;
    }
    true
}

fn email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_\x60{|}~".contains(&c))
        && domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

fn emails(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(',')
        .map(|s| s.trim_matches(|c: char| c.is_ascii_whitespace()))
}

fn current(t: &Tree, id: u32) -> &str {
    t.prop(id, ":edit-value")
        .or_else(|| t.prop(id, "value"))
        .unwrap_or("")
}

fn evaluate(t: &Tree, id: u32) -> Validity {
    let name = tag(t, id);
    let mut v = Validity {
        user: flag(t, id, ":user-validity"),
        custom: t.prop(id, ":custom-error").is_some_and(|s| !s.is_empty()),
        ..Default::default()
    };
    let ty = t.prop(id, "type").unwrap_or("").to_ascii_lowercase();
    let ty = ty.as_str();
    let input = name == "input";
    let numeric = input
        && matches!(
            ty,
            "number" | "date" | "datetime-local" | "week" | "month" | "time" | "range"
        );
    let plain = input
        && !numeric
        && !matches!(
            ty,
            "button"
                | "submit"
                | "image"
                | "reset"
                | "file"
                | "color"
                | "radio"
                | "checkbox"
                | "hidden"
        );
    let text = plain || name == "textarea";
    let readonly = text || (numeric && ty != "range");
    v.candidate = match name {
        "input" => !matches!(ty, "button" | "hidden" | "reset"),
        "button" => !matches!(ty, "button" | "reset"),
        "textarea" | "select" => true,
        _ => false,
    } && !(readonly && flag(t, id, "readonly"))
        && !render::actually_disabled(t, id)
        && !ancestors(t, id).any(|p| tag(t, p) == "datalist");
    let value = current(t, id);
    let required = flag(t, id, "required");
    v.placeholder = (text || (input && ty == "number"))
        && value.is_empty()
        && t.prop(id, "placeholder").is_some();
    if input && ty == "radio" {
        let group = radios(t, id);
        v.missing = group.iter().any(|&n| flag(t, n, "required"))
            && !group.iter().any(|&n| toggle::checked(t, n));
    } else if required {
        v.missing = match (name, ty) {
            ("select", _) => select_missing(t, id),
            ("input", "checkbox") => !toggle::checked(t, id),
            ("input", "file") => !flag(t, id, ":has-files"),
            _ => (text || (numeric && ty != "range")) && value.is_empty(),
        };
    }
    if numeric {
        if !value.is_empty() && range::parse(ty, value).is_none() {
            v.bad = t.prop(id, ":edit-value").is_some();
            v.missing = required && ty != "range";
        }
        range::check(
            &mut v,
            ty,
            value,
            t.prop(id, "min"),
            t.prop(id, "max"),
            t.prop(id, "step"),
            t.prop(id, ":value-attribute"),
        );
    }
    if text && !value.is_empty() {
        if plain {
            v.ty = match ty {
                "email" if flag(t, id, "multiple") => !emails(value).all(email),
                "email" => !email(value),
                "url" => url::Url::parse(value).is_err(),
                _ => false,
            };
            v.pattern = flag(t, id, ":pattern-mismatch");
        }
        if flag(t, id, ":user-edited") {
            let len = value.encode_utf16().count();
            let limit = |attr| {
                t.prop(id, attr)
                    .and_then(|s| s.trim().parse::<usize>().ok())
            };
            v.short = limit("minlength").is_some_and(|min| len < min);
            v.long = limit("maxlength").is_some_and(|max| len > max);
        }
    }
    v
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Pseudo {
    valid: Option<bool>,
    user: bool,
    in_range: Option<bool>,
    placeholder: bool,
}

fn pseudo(t: &Tree, id: u32) -> Pseudo {
    if matches!(tag(t, id), "form" | "fieldset") {
        let valid = controls(t, id).all(|n| {
            let v = evaluate(t, n);
            !v.candidate || v.valid()
        });
        return Pseudo {
            valid: Some(valid),
            ..Default::default()
        };
    }
    let v = evaluate(t, id);
    Pseudo {
        valid: v.candidate.then(|| v.valid()),
        user: v.user && v.candidate,
        in_range: (v.candidate && v.ranged).then_some(!v.under && !v.over),
        placeholder: v.placeholder,
    }
}

#[derive(Default)]
pub(crate) struct Observed {
    states: std::cell::RefCell<std::collections::HashMap<u32, Pseudo>>,
    pub dirty: bool,
}

impl Observed {
    pub fn forget(&mut self, id: u32) {
        self.states.get_mut().remove(&id);
    }
}

pub(crate) fn matches(t: &Tree, id: u32, selector: &str, observe: bool) -> bool {
    if !control(t, id) && tag(t, id) != "form" {
        return false;
    }
    let state = pseudo(t, id);
    if observe {
        t.validation.states.borrow_mut().insert(id, state);
    }
    match selector {
        ":valid" => state.valid == Some(true),
        ":invalid" => state.valid == Some(false),
        ":user-valid" => state.user && state.valid == Some(true),
        ":user-invalid" => state.user && state.valid == Some(false),
        ":in-range" => state.in_range == Some(true),
        ":out-of-range" => state.in_range == Some(false),
        ":placeholder-shown" => state.placeholder,
        _ => false,
    }
}

pub(crate) fn changed(t: &mut Tree) -> Vec<u32> {
    if !std::mem::take(&mut t.validation.dirty) {
        return Vec::new();
    }
    let mut watch = std::mem::take(t.validation.states.get_mut());
    let mut ids = Vec::new();
    for (&id, old) in &mut watch {
        let state = pseudo(t, id);
        if *old != state {
            ids.push(id);
            *old = state;
        }
    }
    *t.validation.states.get_mut() = watch;
    ids
}

fn write(t: &mut Tree, id: u32, name: &str, value: Option<String>) {
    if t.prop(id, name) != value.as_deref() {
        let key = t.intern(name);
        t.set_prop(id, key, value);
    }
}

pub(crate) fn edit(t: &mut Tree, id: u32, value: Option<&str>, commit_now: bool) {
    if !matches!(tag(t, id), "input" | "textarea" | "select") {
        return;
    }
    if let Some(value) = value {
        write(t, id, ":edit-value", Some(value.into()));
    }
    write(t, id, ":user-edited", Some(String::new()));
    if commit_now {
        commit(t, id);
    }
}

pub(crate) fn commit(t: &mut Tree, id: u32) {
    write(t, id, ":user-validity", Some(String::new()));
}

pub(crate) fn blur(t: &mut Tree, id: u32) {
    if flag(t, id, ":user-edited") {
        commit(t, id);
    }
    bubble::dismiss(id);
}

pub(crate) fn assigned(t: &mut Tree, id: u32) {
    write(t, id, ":user-edited", None);
    write(t, id, ":edit-value", None);
}
