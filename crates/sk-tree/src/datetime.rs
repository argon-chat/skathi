use crate::{
    native_dom, render,
    tree::{self, Tree},
    windows, EventPayload,
};
use gpui::{
    div, prelude::*, px, AnyElement, App, Div, KeyDownEvent, MouseButton, Refineable, Role,
    Stateful, Window,
};
use sk_css::DatePart::{self, *};
use sk_elements::datetime::{days, iso_week, shift_month, ymd, Kind, Spec, DAY, WEEK};
use sk_locale::Calendar;
use sk_runtime::{
    host, host_fn,
    redjs::{glue, webapi::util::*},
};
use std::ffi::c_void;

pub(crate) fn spec(t: &Tree, id: u32) -> Option<Spec> {
    if t.name(t.node(id)?.tag) != "input" {
        return None;
    }
    let kind = Kind::of(t.prop(id, "type")?)?;
    Some(Spec::new(
        kind,
        t.prop(id, "min"),
        t.prop(id, "max"),
        t.prop(id, "step"),
        t.prop(id, ":value-attribute"),
    ))
}

pub(crate) fn usable(t: &Tree, id: u32) -> bool {
    spec(t, id).is_some()
        && !render::actually_disabled(t, id)
        && !t.prop(id, "readonly").is_some_and(|s| s != "false")
}

pub(crate) fn calendar(t: &Tree, mut id: u32) -> &'static Calendar {
    for _ in 0..4096 {
        let Some(node) = t.node(id) else { break };
        if let Some(tag) = t.prop(id, "lang").filter(|s| !s.is_empty()) {
            return sk_locale::calendar(tag);
        }
        if node.parent == id || node.parent == 0 {
            break;
        }
        id = node.parent;
    }
    sk_locale::calendar(
        sk_locale::preferences()
            .first()
            .map_or("en", String::as_str),
    )
}

pub(crate) fn today() -> i64 {
    let now = jiff::Zoned::now();
    days(now.year().into(), now.month().into(), now.day().into())
}

host_fn!(pub(crate) fn sanitize(g, args) {
    let id = crate::arg_id(args.arg(0));
    let Some(kind) = tree::read_tree(|t| spec(t, id).map(|s| s.kind)) else {
        return crate::ret_string("");
    };
    let value = if let Some(n) = args.arg(1).as_number() {
        if !n.is_finite() {
            String::new()
        } else if kind == Kind::Time {
            kind.format(n.trunc().rem_euclid(DAY as f64) as i64)
        } else {
            kind.format(n as i64)
        }
    } else {
        let raw = unsafe { read_string(g, args.arg(1).0) }.unwrap_or_default();
        kind.sanitize(&raw)
    };
    crate::ret_string(&value)
});

host_fn!(pub(crate) fn number(g, args) {
    let id = crate::arg_id(args.arg(0));
    let value = unsafe { read_string(g, args.arg(1).0) }.unwrap_or_default();
    let n = tree::read_tree(|t| spec(t, id)?.kind.parse(&value));
    enc_f64(n.map_or(f64::NAN, |x| x as f64))
});

unsafe fn date_kind(g: *mut c_void, this: u64) -> Option<Kind> {
    let id = unsafe { native_dom::node_id(g, this) }?;
    tree::read_tree(|t| spec(t, id).map(|s| s.kind).filter(|k| *k != Kind::Local))
}

host_fn!(fn get_date(g, args) {
    unsafe {
        let this = args.this().0;
        let Some(kind) = date_kind(g, this) else { return NULL };
        let Some(n) = read_string(g, get(g, this, "value")).and_then(|v| kind.parse(&v)) else {
            return NULL;
        };
        let ms = enc_f64(kind.date_ms(n) as f64);
        let mut out = UNDEF;
        match glue::rjs_construct(g, get(g, host::global(g), "Date"), &ms, 1, &mut out) {
            0 => out,
            1 => { glue::rjs_throw(g, out); UNDEF }
            _ => NULL,
        }
    }
});

host_fn!(fn set_date(g, args) {
    unsafe {
        let this = args.this().0;
        let Some(kind) = date_kind(g, this) else {
            return host::throw(g, "InvalidStateError", "Use a date, month, week or time input for valueAsDate");
        };
        let value = args.arg(0).0;
        let mut info = glue::RjsBrandInfo::default();
        let text = if value == NULL || value == UNDEF {
            String::new()
        } else if !is_cell(value) || glue::rjs_brand(g, value, &mut info) != glue::brand::DATE {
            return throw_type_error(g, "Assign a Date or null to valueAsDate");
        } else if info.number.is_nan() || (kind != Kind::Time && info.number < (sk_elements::datetime::MIN_DAY * DAY) as f64) {
            String::new()
        } else {
            kind.format(kind.from_ms(info.number as i64))
        };
        glue::rjs_set(g, this, key(g, "value"), js_string(g, &text));
        UNDEF
    }
});

pub(crate) unsafe fn install(g: *mut c_void, proto: u64) {
    unsafe { native_dom::accessor(g, proto, "valueAsDate", get_date, Some(set_date)) }
}

#[derive(Clone, Debug)]
struct Segment {
    part: DatePart,
    value: Option<i64>,
}
impl Segment {
    fn limits(&self, cal: &Calendar) -> (i64, i64, usize) {
        match self.part {
            Year => (1, 275760, 4),
            Month => (1, 12, 2),
            Day => (1, 31, 2),
            Week => (1, 53, 2),
            Hour if cal.hour12 => (1, 12, 2),
            Hour => (0, 23, 2),
            AmPm => (0, 1, 1),
            Millisecond => (0, 999, 3),
            _ => (0, 59, 2),
        }
    }

    fn text_index(&self) -> usize {
        match self.part {
            Year => 0,
            Month => 1,
            Week => 2,
            Day => 3,
            Hour => 4,
            Minute => 5,
            Second => 6,
            AmPm => 7,
            Millisecond => 8,
            _ => unreachable!(),
        }
    }

    fn display(&self, cal: &Calendar) -> String {
        match self.value {
            None => String::new(),
            Some(v) if self.part == AmPm => cal.periods[v as usize].into(),
            Some(v) => format!("{v:0width$}", width = self.limits(cal).2),
        }
    }
}

pub(crate) fn time_parts(spec: Spec, n: i64, cal: &Calendar) -> Vec<(DatePart, i64)> {
    let mut parts = vec![(Hour, 3_600_000), (Minute, 60_000)];
    let show = |unit| {
        [spec.step.unwrap_or(0), spec.base, n]
            .iter()
            .any(|v| v % unit != 0)
    };
    if show(60_000) {
        parts.push((Second, 1000))
    }
    if show(1000) {
        parts.push((Millisecond, 1))
    }
    if cal.hour12 {
        parts.insert(
            if cal.period_first { 0 } else { parts.len() },
            (AmPm, DAY / 2),
        );
    }
    parts
}

#[derive(Clone, Debug)]
pub(crate) struct Edit {
    kind: Kind,
    calendar: &'static Calendar,
    fields: Vec<Segment>,
    active: usize,
    digits: String,
    advanced: bool,
}

impl Edit {
    fn new(spec: Spec, raw: &str, cal: &'static Calendar) -> Self {
        let kind = spec.kind;
        let n = kind.parse(raw);
        let ms = kind.date_ms(n.unwrap_or_default());
        let (y, m, d) = ymd(ms.div_euclid(DAY));
        let mut fields = Vec::new();
        let mut push = |part, value| {
            fields.push(Segment {
                part,
                value: n.map(|_| value),
            })
        };
        if kind == Kind::Week {
            let (y, w) = iso_week(ms.div_euclid(DAY));
            if cal.order.starts_with('y') {
                push(Year, y);
                push(Week, w)
            } else {
                push(Week, w);
                push(Year, y)
            }
        } else if kind != Kind::Time {
            for part in cal.order.chars() {
                match part {
                    'y' => push(Year, y),
                    'm' => push(Month, m),
                    'd' if kind != Kind::Month => push(Day, d),
                    _ => {}
                }
            }
        }
        if kind.has_time() {
            for (p, unit) in time_parts(spec, ms, cal) {
                if p == Hour && cal.hour12 {
                    push(Hour, (ms.div_euclid(unit) - 1).rem_euclid(12) + 1);
                    continue;
                }
                let scale = match p {
                    Hour => 24,
                    AmPm => 2,
                    Millisecond => 1000,
                    _ => 60,
                };
                push(p, ms.div_euclid(unit).rem_euclid(scale))
            }
        }
        Self {
            kind,
            calendar: cal,
            fields,
            active: 0,
            digits: String::new(),
            advanced: false,
        }
    }
    fn read(t: &Tree, id: u32, spec: Spec) -> Self {
        let mut edit = Self::new(spec, t.prop(id, "value").unwrap_or(""), calendar(t, id));
        if let Some(old) = t.date_edits.get(&id).filter(|e| e.kind == spec.kind) {
            if old
                .fields
                .iter()
                .map(|f| f.part)
                .eq(edit.fields.iter().map(|f| f.part))
            {
                return Self {
                    calendar: edit.calendar,
                    ..old.clone()
                };
            }
            if old.calendar.hour12 != edit.calendar.hour12 && old.number().is_some() {
                return edit;
            }
            for f in &mut edit.fields {
                if f.part == Hour && old.calendar.hour12 != edit.calendar.hour12 {
                    continue;
                }
                if let Some(prev) = old.fields.iter().find(|p| p.part == f.part) {
                    f.value = prev.value;
                }
            }
        }
        edit
    }
    fn number(&self) -> Option<i64> {
        let mut y = 0;
        let mut m = 1;
        let mut d = 1;
        let mut w = 0;
        let mut time = 0;
        for f in &self.fields {
            let x = f.value?;
            match f.part {
                Year => y = x,
                Month => m = x,
                Day => d = x,
                Week => w = x,
                Hour if self.calendar.hour12 => time += (x % 12) * 3_600_000,
                Hour => time += x * 3_600_000,
                AmPm => time += x * (DAY / 2),
                Minute => time += x * 60_000,
                Second => time += x * 1000,
                Millisecond => time += x,
                _ => unreachable!(),
            }
        }
        let n = match self.kind {
            Kind::Time => time,
            Kind::Week => return self.kind.parse(&format!("{y:04}-W{w:02}")),
            Kind::Month => (y - 1970) * 12 + m - 1,
            _ => {
                if d > sk_elements::datetime::days_in_month(y, m) {
                    return None;
                }
                days(y, m, d) * DAY + time
            }
        };
        let (lo, hi) = self.kind.limits();
        (lo..=hi).contains(&n).then_some(n)
    }
    pub(crate) fn incomplete(&self) -> bool {
        (!self.digits.is_empty() || self.fields.iter().any(|s| s.value.is_some()))
            && self.number().is_none()
    }
    fn select(&mut self, index: usize) {
        self.active = index;
        self.digits.clear();
        self.advanced = false;
    }
    fn advance(&mut self, forward: bool) -> bool {
        let next = if forward {
            self.active + 1
        } else {
            self.active.wrapping_sub(1)
        };
        if next >= self.fields.len() {
            return false;
        }
        self.select(next);
        true
    }
    fn digit(&mut self, ch: char) {
        let f = &mut self.fields[self.active];
        if f.part == AmPm {
            return;
        }
        let (lo, hi, width) = f.limits(self.calendar);
        self.digits.push(ch);
        let mut n = self.digits.parse::<i64>().unwrap_or_default();
        if n > hi {
            self.digits = ch.to_string();
            n = self.digits.parse().unwrap_or_default();
        }
        f.value = (n >= lo && (f.part != Year || self.digits.len() == width)).then_some(n);
        self.advanced = false;
        if self.digits.len() == width || n * 10 > hi {
            self.digits.clear();
            self.advanced = self.advance(true);
        }
    }
    fn period(&mut self, pm: bool) {
        if let Some(index) = self.fields.iter().position(|f| f.part == AmPm) {
            self.select(index);
            self.fields[index].value = Some(i64::from(pm));
            if self.calendar.period_first {
                self.advance(true);
            }
        }
    }

    fn step(&mut self, spec: Spec, delta: i64) {
        self.select(self.active);
        if let Some(n) = self.number() {
            let ms = self.kind.date_ms(n);
            let unit = match self.fields[self.active].part {
                Year | Month => {
                    let shift = if self.fields[self.active].part == Year {
                        12
                    } else {
                        1
                    };
                    if self.kind == Kind::Month {
                        let stride = shift.max(spec.step.unwrap_or(1));
                        return self.replace(spec, n + delta * stride);
                    }
                    let next = if self.kind == Kind::Week {
                        let (y, w) = iso_week(ms / DAY);
                        let year = (y + delta).clamp(1, 275760);
                        let first = sk_elements::datetime::monday(days(year, 1, 4));
                        let last = sk_elements::datetime::monday(days(year, 12, 28));
                        ((first + 7 * (w - 1)).min(last)) * DAY
                    } else {
                        shift_month(ms.div_euclid(DAY), delta * shift) * DAY + ms.rem_euclid(DAY)
                    };
                    return self.replace(spec, self.kind.from_ms(next));
                }
                AmPm => {
                    let next = if ms.rem_euclid(DAY) < DAY / 2 {
                        ms + DAY / 2
                    } else {
                        ms - DAY / 2
                    };
                    return self.replace(spec, self.kind.from_ms(next));
                }
                Week => WEEK,
                Day => DAY,
                Hour => 3_600_000,
                Minute => 60_000,
                Second => 1000,
                _ => 1,
            };
            let stride = spec.step.unwrap_or(1).max(unit);
            self.replace(spec, self.kind.from_ms(ms + delta * stride));
        } else {
            let field = &mut self.fields[self.active];
            let (lo, hi, _) = field.limits(self.calendar);
            field.value = Some(match field.value {
                Some(x) => lo + (x - lo + delta).rem_euclid(hi - lo + 1),
                None if field.part == Year => ymd(today()).0,
                None if delta < 0 => hi,
                None => lo,
            });
        }
    }
    fn replace(&mut self, spec: Spec, n: i64) {
        if let Some(n) = spec.nearest(n) {
            let next = Self::new(spec, &self.kind.format(n), self.calendar);
            for field in &mut self.fields {
                field.value = next
                    .fields
                    .iter()
                    .find(|f| f.part == field.part)
                    .and_then(|f| f.value)
                    .or(Some(0));
            }
        }
    }
}

pub(crate) fn write(id: u32, value: String, window: &mut Window, cx: &mut App) {
    if tree::read_tree(|t| t.prop(id, "value").unwrap_or("") == value) {
        return;
    }
    crate::text_control::begin_edit(id);
    tree::with_tree(|t| {
        let key = t.intern("value");
        t.set_prop(id, key, Some(value.clone()));
    });
    render::js_dispatch_app(
        id,
        tree::EV_INPUT,
        &EventPayload {
            key: Some(&value),
            ..Default::default()
        },
        window,
        cx,
    );
}

fn update(
    id: u32,
    window: &mut Window,
    cx: &mut App,
    edit: impl FnOnce(&mut Edit, Spec) -> bool,
) -> bool {
    let Some(next) = tree::with_tree(|t| {
        let spec = spec(t, id)?;
        if !usable(t, id) {
            return None;
        }
        let mut state = Edit::read(t, id, spec);
        if !edit(&mut state, spec) {
            return None;
        }
        let current = state.number();
        let next = (current != spec.kind.parse(t.prop(id, "value").unwrap_or_default()))
            .then(|| current.map(|n| spec.kind.format(n)).unwrap_or_default());

        t.date_edits.insert(id, state);
        t.validation.invalidate(false);
        t.touch_repaint(id);
        Some(next)
    }) else {
        return false;
    };
    if let Some(next) = next {
        write(id, next, window, cx);
    }
    render::request_repaint(window, cx);
    true
}

fn tab(forward: bool, window: &mut Window, cx: &mut App) {
    let id = windows::focused_node(windows::key(window));
    if crate::date_picker::open_in(window) {
        return;
    }
    if update(id, window, cx, |e, _| e.advance(forward)) {
        cx.stop_propagation()
    } else {
        windows::here(window, |w| w.date_tab = Some(forward));
    }
}

pub(crate) fn enter(t: &mut Tree, id: u32, forward: bool) {
    if let Some(spec) = spec(t, id) {
        let mut edit = Edit::read(t, id, spec);
        edit.select(if forward { 0 } else { edit.fields.len() - 1 });
        t.date_edits.insert(id, edit);
        t.touch(id);
    }
}

pub(crate) fn bind_root<E: InteractiveElement>(e: E) -> E {
    e.capture_action(|_: &sk_elements::FocusNext, w, c| tab(true, w, c))
        .capture_action(|_: &sk_elements::FocusPrev, w, c| tab(false, w, c))
        .on_key_down(|ev: &KeyDownEvent, window, cx| {
            let id = windows::focused_node(windows::key(window));
            let mods = &ev.keystroke.modifiers;
            if mods.control || mods.platform || windows::here(window, |w| w.key_prevented) {
                return;
            }
            let key = ev.keystroke.key.as_str();
            if mods.alt {
                if key == "down" && tree::read_tree(|t| usable(t, id)) {
                    window.prevent_default();
                    crate::date_picker::activate(id, window, cx)
                }
                return;
            }
            let text = ev.keystroke.key_char.as_deref().unwrap_or(key);
            if update(id, window, cx, |edit, spec| {
                match key {
                    "left" | "right" => {
                        edit.advance(key == "right");
                    }
                    "up" | "down" => edit.step(spec, if key == "up" { 1 } else { -1 }),
                    "backspace" | "delete" => {
                        edit.select(edit.active);
                        edit.fields[edit.active].value = None;
                    }
                    _ if edit.calendar.hour12
                        && spec.kind.has_time()
                        && matches!(text, "a" | "A" | "p" | "P") =>
                    {
                        edit.period(text.eq_ignore_ascii_case("p"))
                    }
                    _ if text.len() == 1 && text.as_bytes()[0].is_ascii_digit() => {
                        edit.digit(text.as_bytes()[0] as char)
                    }
                    _ if matches!(text, "/" | "." | "-" | ":" | " " | "T" | ",")
                        || (text.len() == 1 && edit.calendar.time_sep.contains(text)) =>
                    {
                        if !edit.advanced {
                            edit.advance(true);
                        }
                        edit.advanced = false;
                    }
                    _ => return false,
                }
                true
            }) {
                window.prevent_default();
            }
        })
}

pub(crate) fn on_accent(accent: gpui::Hsla) -> gpui::Hsla {
    let [r, g, b] = {
        let c = accent.to_rgb();
        [c.r, c.g, c.b].map(sk_css::to_linear)
    };
    if 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179 {
        gpui::black()
    } else {
        gpui::white()
    }
}

pub(crate) fn field(
    mut outer: Stateful<Div>,
    t: &Tree,
    id: u32,
    spec: Spec,
    window: &Window,
    inert: bool,
) -> AnyElement {
    let cal = calendar(t, id);
    let edit = Edit::read(t, id, spec);
    let focused = windows::focused_node(windows::key(window)) == id;
    let dark = crate::scheme::declared(t, id, window).unwrap_or_else(|| {
        windows::env_of(windows::key(window))
            .unwrap_or_else(crate::env)
            .dark
    });
    let accent = crate::toggle::accent(t, id, dark);
    let parts = t
        .node(id)
        .and_then(|n| n.computed.as_ref())
        .and_then(|c| c.date_parts.as_ref());
    let styled = |mut el: Div, part: DatePart| {
        if let Some(p) = parts.and_then(|parts| parts[part as usize].as_ref()) {
            let (style, _) = p.resolve(
                windows::here(window, |w| w.active == Some(id)),
                tree::is_hovered(id),
                focused && window.last_input_was_keyboard(),
                focused,
                focused,
            );
            el.style().refine(style);
        }
        el
    };
    outer
        .style()
        .size
        .width
        .get_or_insert(px(64. + edit.fields.len() as f32 * 32.).into());
    outer.style().size.height.get_or_insert(px(28.).into());
    let mut fields = div().flex().items_center().flex_none();
    for (index, f) in edit.fields.iter().enumerate() {
        let sep = match f.part {
            Hour | AmPm if index > 0 => " ",
            Minute | Second => cal.time_sep,
            Millisecond => ".",
            _ if index == 0 => "",
            _ => cal.date_sep,
        };
        if !sep.is_empty() {
            fields = fields.child(styled(div().child(sep), Text))
        }
        if f.part == Week {
            fields = fields.child(styled(div().child("W"), Text));
        }
        let (lo, hi, _) = f.limits(cal);
        let selected = focused && edit.active == index;
        let value = if edit.active == index && !edit.digits.is_empty() {
            edit.digits.clone()
        } else {
            f.display(cal)
        };
        let label = if value.is_empty() {
            cal.text.placeholders[f.text_index()].to_owned()
        } else {
            value.clone()
        };
        let base = div()
            .px(px(1.))
            .rounded(px(2.))
            .when(selected, |el| el.bg(accent).text_color(on_accent(accent)));
        let mut part = styled(base, f.part)
            .id(index)
            .role(Role::SpinButton)
            .aria_label(cal.text.labels[f.text_index()])
            .aria_value(value)
            .aria_min_numeric_value(lo as f64)
            .aria_max_numeric_value(hi as f64)
            .aria_selected(selected);
        if let Some(n) = f.value {
            part = part.aria_numeric_value(n as f64)
        }
        if selected && !crate::date_picker::is_open(id) {
            part = part.aria_active_descendant()
        }
        if !inert {
            part = part.on_mouse_down(MouseButton::Left, move |_, w, c| {
                update(id, w, c, |e, _| {
                    if index >= e.fields.len() {
                        return false;
                    }
                    e.select(index);
                    true
                });
            })
        }
        fields = fields.child(part.child(label));
        if !cal.date_suffix.is_empty()
            && matches!(f.part, Year | Month | Day)
            && edit
                .fields
                .get(index + 1)
                .is_none_or(|next| matches!(next.part, Hour | AmPm))
        {
            fields = fields.child(styled(div().child(cal.date_suffix), Text));
        }
    }
    let body = styled(
        div()
            .flex()
            .flex_1()
            .overflow_hidden()
            .child(styled(fields, Fields)),
        DatePart::Edit,
    );
    let mut button = styled(
        div().px(px(4.)).text_size(px(16.)).cursor_pointer(),
        Indicator,
    )
    .id("picker")
    .role(Role::Button)
    .aria_label(cal.text.choose)
    .aria_expanded(crate::date_picker::is_open(id));
    if !inert {
        button = button.on_mouse_down(MouseButton::Left, move |_, w, c| {
            crate::date_picker::activate(id, w, c)
        })
    }
    outer
        .child(
            div()
                .flex()
                .items_center()
                .size_full()
                .child(body)
                .child(button.child(if spec.kind == Kind::Time {
                    "◷"
                } else {
                    "▦"
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locale_order_and_separators() {
        let spec = Spec::new(Kind::Date, None, None, None, None);
        for (locale, digits) in [
            ("en-US", "12152026"),
            ("en-GB", "15122026"),
            ("en-IE", "15122026"),
            ("de", "15122026"),
            ("ja", "20261215"),
        ] {
            let cal = sk_locale::calendar(locale);
            let mut edit = Edit::new(spec, "", cal);
            for c in digits.chars() {
                edit.digit(c)
            }
            assert_eq!(edit.number(), spec.kind.parse("2026-12-15"));
        }
    }

    #[test]
    fn day_period_and_hour_round_trip() {
        let spec = Spec::new(Kind::Time, None, None, None, None);
        for lang in [
            "en-US", "en-IN", "en-AU", "ko", "hi", "ar", "zh-TW", "es-US",
        ] {
            let cal = sk_locale::calendar(lang);
            for (raw, hour, period) in [("00:15", 12, 0), ("12:15", 12, 1), ("19:30", 7, 1)] {
                let mut e = Edit::new(spec, raw, cal);
                let read = |part| {
                    e.fields
                        .iter()
                        .find(|f| f.part == part)
                        .and_then(|f| f.value)
                };
                assert_eq!(read(Hour), Some(hour));
                assert_eq!(read(AmPm), Some(period));
                assert_eq!(e.number(), spec.kind.parse(raw));
                e.select(e.fields.iter().position(|f| f.part == AmPm).unwrap());
                e.step(spec, 1);
                assert_eq!(
                    e.number(),
                    spec.kind.parse(raw).map(|ms| (ms + DAY / 2) % DAY)
                );
            }
        }
    }

    #[test]
    fn month_segment_respects_quarterly_steps() {
        let spec = Spec::new(Kind::Month, Some("2026-01"), None, Some("3"), None);
        let mut edit = Edit::new(spec, "2026-10", sk_locale::calendar("en-GB"));
        edit.step(spec, 1);
        assert_eq!(edit.number(), spec.kind.parse("2027-01"));
        edit.step(spec, -1);
        assert_eq!(edit.number(), spec.kind.parse("2026-10"));
    }

    #[test]
    fn arrow_in_day_carries_across_year() {
        let spec = Spec::new(Kind::Date, None, None, None, None);
        let mut edit = Edit::new(spec, "2026-12-31", sk_locale::calendar("en-GB"));
        edit.step(spec, 1);
        assert_eq!(edit.number(), spec.kind.parse("2027-01-01"));
        edit.step(spec, -1);
        assert_eq!(edit.number(), spec.kind.parse("2026-12-31"));
    }
}
