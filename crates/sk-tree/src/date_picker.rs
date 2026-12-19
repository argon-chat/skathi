use crate::{
    datetime,
    popup::{self, Slot},
    render,
    tree::{self, Tree},
    windows::{self, WinKey},
    EventPayload,
};
use gpui::{
    div, prelude::*, px, rgb, AnyElement, App, Bounds, Div, KeyDownEvent, KeyUpEvent, MouseButton,
    Pixels, Point, Role, VnHitKind, Window,
};
use sk_elements::datetime::{days, shift_month, ymd, Kind, Spec, DAY, MAX_DAY, MIN_DAY};
use sk_runtime::{host_fn, redjs::webapi::util::UNDEF};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, PartialEq)]
pub(crate) struct View {
    spec: Spec,
    cal: &'static sk_locale::Calendar,
    dark: bool,
    accent: gpui::Hsla,
    cursor: i64,
    column: usize,
}

struct Open {
    owner: WinKey,
    input: u32,
    view: View,
    bounds: Option<Bounds<Pixels>>,
    value: String,
}
thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    static REQUEST: Cell<Option<u32>> = const { Cell::new(None) };
    static SWALLOW: Cell<Option<WinKey>> = const { Cell::new(None) };
}

pub(crate) fn is_open(id: u32) -> bool {
    OPEN.with_borrow(|o| o.as_ref().is_some_and(|o| o.input == id))
}
pub(crate) fn open_in(window: &Window) -> bool {
    OPEN.with_borrow(|o| o.as_ref().is_some_and(|o| o.owner == windows::key(window)))
}
fn request(id: u32) {
    tree::with_tree(|t| {
        if datetime::usable(t, id) && !is_open(id) {
            REQUEST.set(Some(id));
            t.touch_repaint(id);
        }
    })
}
host_fn!(pub(crate) fn show(_g, args) {
    request(crate::arg_id(args.arg(0)));
    UNDEF
});
pub(crate) fn activate(id: u32, window: &mut Window, cx: &mut App) {
    if tree::read_tree(|t| datetime::usable(t, id))
        && render::js_dispatch_app(
            id,
            tree::EV_SHOWPICKER,
            &EventPayload::default(),
            window,
            cx,
        )
    {
        request(id);
        render::request_repaint(window, cx)
    }
}

fn settle(o: Open, choose: bool, window: &mut Window, cx: &mut App) {
    popup::close(Slot::Date, o.input, cx);
    let id = o.input;
    if tree::read_tree(|t| datetime::usable(t, id)) {
        if choose {
            let spec = o.view.spec;
            let n = spec.kind.from_ms(o.view.cursor);
            if spec.allowed(n) {
                tree::with_tree(|t| {
                    t.date_edits.remove(&id);
                });
                datetime::write(id, spec.kind.format(n), window, cx);
            }
        }
        render::commit_input(id, window, cx);
    }
    tree::with_tree(|t| t.touch(windows::root_of(o.owner)));
    render::request_repaint(window, cx)
}

fn close(window: &mut Window, cx: &mut App) {
    if let Some(o) = OPEN.take() {
        settle(o, false, window, cx)
    }
}

pub(crate) fn layer(t: &Tree, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let owner = windows::key(window);
    let new = REQUEST
        .get()
        .filter(|&id| windows::window_of_node_in(t, id) == owner);
    if new.is_some() {
        REQUEST.set(None);
        if let Some(old) = OPEN.take() {
            window.defer(cx, move |w, c| settle(old, false, w, c))
        }
    }
    let id = new.or_else(|| {
        OPEN.with_borrow(|o| o.as_ref().filter(|o| o.owner == owner).map(|o| o.input))
    })?;
    if !datetime::usable(t, id)
        || !window.is_window_active()
        || popup::owner_moved(Slot::Date, window)
    {
        if let Some(o) = OPEN.take() {
            window.defer(cx, move |w, c| settle(o, false, w, c))
        }
        return None;
    }
    let spec = datetime::spec(t, id)?;
    let value = t.prop(id, "value").unwrap_or("");
    let dark = crate::scheme::declared(t, id, window)
        .unwrap_or_else(|| windows::env_of(owner).unwrap_or_else(crate::env).dark);
    let cal = datetime::calendar(t, id);
    let accent = crate::toggle::accent(t, id, dark);
    let view = OPEN.with_borrow_mut(|state| {
        if state
            .as_ref()
            .is_none_or(|o| o.view.spec != spec || o.value != value)
        {
            let n = spec
                .kind
                .parse(value)
                .unwrap_or_else(|| spec.kind.from_ms(datetime::today() * DAY));
            let cursor = spec.kind.date_ms(spec.nearest(n).unwrap_or(n));
            *state = Some(Open {
                owner,
                input: id,
                view: View {
                    spec,
                    cal,
                    dark,
                    accent,
                    cursor,
                    column: 0,
                },
                bounds: None,
                value: value.to_owned(),
            });
        }
        let o = state.as_mut().unwrap();
        o.view.dark = dark;
        o.view.accent = accent;
        o.view.cal = cal;
        o.view.clone()
    });
    let pos = window.mouse_position();
    Some(
        popup::Popup {
            slot: Slot::Date,
            anchor: id,
            fallback: (pos.x.into(), pos.y.into(), 0., 0.),
            gap: 4.,
            margin: 24.,
            inherit_text: false,
            widget: popup::Widget::Date(Rc::new(view)),
            placed: |k, id, b| {
                OPEN.with_borrow_mut(|state| {
                    if let Some(o) = state.as_mut().filter(|o| o.owner == k && o.input == id) {
                        o.bounds = Some(b)
                    }
                })
            },
            dismiss: close,
        }
        .into_element(),
    )
}

pub(crate) fn covers(window: &Window, p: Point<Pixels>) -> bool {
    OPEN.with_borrow(|state| {
        state.as_ref().is_some_and(|o| {
            o.owner == windows::key(window) && o.bounds.is_some_and(|b| b.contains(&p))
        })
    })
}

pub(crate) fn refine(kind: VnHitKind, p: Point<Pixels>, window: &mut Window, cx: &mut App) -> bool {
    let key = windows::key(window);
    if kind == VnHitKind::Up && SWALLOW.get() == Some(key) {
        SWALLOW.set(None);
    } else if !open_in(window) {
        return false;
    } else if !covers(window, p) {
        if kind == VnHitKind::Up {
            return false;
        }
        if let Some(o) = OPEN.take() {
            window.defer(cx, move |w, c| settle(o, false, w, c))
        }
        if kind == VnHitKind::Scroll {
            return false;
        }
        SWALLOW.set(Some(key))
    }
    crate::select::hit_nothing(kind, window);
    true
}

#[derive(Clone, Copy)]
enum Action {
    Move(i64, usize),
    Choose(i64),
    Accept,
}

fn act(action: Action, window: &mut Window, cx: &mut App) {
    let Some(owner) = OPEN.with_borrow(|o| o.as_ref().map(|o| o.owner)) else {
        return;
    };
    popup::in_window(owner, window, cx, move |window, cx| {
        let Some(mut o) = OPEN.take() else { return };
        match action {
            Action::Move(ms, col) => {
                o.view.cursor = ms;
                o.view.column = col;
            }
            Action::Choose(ms) => o.view.cursor = ms,
            Action::Accept => {}
        }
        if !matches!(action, Action::Move(..))
            && o.view.spec.allowed(o.view.spec.kind.from_ms(o.view.cursor))
        {
            settle(o, true, window, cx);
        } else {
            OPEN.set(Some(o));
            tree::with_tree(|t| t.touch(windows::root_of(owner)));
            render::request_repaint(window, cx);
        }
    });
}

fn key(key: &str, window: &mut Window, cx: &mut App) {
    if !open_in(window) {
        return;
    }
    cx.stop_propagation();
    if key == "escape" {
        return close(window, cx);
    }
    let action = OPEN.with_borrow(|o| o.as_ref()?.view.key(key));
    if let Some(action) = action {
        act(action, window, cx)
    }
}
pub(crate) fn bind_root<E: InteractiveElement>(el: E) -> E {
    el.capture_key_down(|ev: &KeyDownEvent, w, c| {
        let k = ev.keystroke.key.as_str();
        if ev.keystroke.modifiers.alt && open_in(w) && matches!(k, "up" | "down") {
            c.stop_propagation();
            if k == "up" {
                close(w, c)
            }
        } else {
            key(k, w, c)
        }
    })
    .capture_key_up(|_: &KeyUpEvent, w, c| {
        if open_in(w) {
            c.stop_propagation()
        }
    })
    .capture_action(|_: &sk_elements::FocusNext, w, c| key("tab", w, c))
    .capture_action(|_: &sk_elements::FocusPrev, w, c| key("backtab", w, c))
}

impl View {
    fn day(&self) -> i64 {
        self.cursor.div_euclid(DAY)
    }
    fn at_day(&self, day: i64) -> Option<i64> {
        if !(MIN_DAY..=MAX_DAY).contains(&day) {
            return None;
        }
        let kind = self.spec.kind;
        let n = kind.from_ms(day * DAY + self.cursor.rem_euclid(DAY));
        if kind == Kind::Local {
            let next = self.spec.nearest(n)?;
            return (next.div_euclid(DAY) == day).then_some(next);
        }
        self.spec.allowed(n).then(|| kind.date_ms(n))
    }
    fn cols(&self) -> Vec<i64> {
        let mut cols = Vec::new();
        if self.spec.kind != Kind::Time {
            cols.push(DAY)
        }
        if self.spec.kind.has_time() {
            cols.extend(
                datetime::time_parts(self.spec, self.cursor, self.cal)
                    .iter()
                    .map(|p| p.1),
            )
        }
        cols
    }
    fn first_weekday(&self) -> i64 {
        if self.spec.kind == Kind::Week {
            0
        } else {
            self.cal.first
        }
    }
    fn week_start(&self, day: i64) -> i64 {
        day - (day + 3 - self.first_weekday()).rem_euclid(7)
    }
    fn page(&self, dir: i64) -> Option<Action> {
        let kind = self.spec.kind;
        let month = kind == Kind::Month;
        let day = shift_month(self.day(), if month { dir * 12 } else { dir });
        let page = |d| {
            let (y, m, _) = ymd(d);
            if month {
                y
            } else {
                y * 12 + m
            }
        };
        let first = page(kind.date_ms(self.spec.min).div_euclid(DAY));
        let last = page(kind.date_ms(self.spec.max).div_euclid(DAY));
        if self.spec.min > self.spec.max
            || page(day) == page(self.day())
            || !(first..=last).contains(&page(day))
        {
            return None;
        }
        let day = if kind == Kind::Week && page(sk_elements::datetime::monday(day)) != page(day) {
            day + 7
        } else {
            day
        };
        let n = kind
            .from_ms(day * DAY + self.cursor.rem_euclid(DAY))
            .clamp(self.spec.min, self.spec.max);
        Some(Action::Move(kind.date_ms(n), 0))
    }
    fn key(&self, key: &str) -> Option<Action> {
        let cols = self.cols();
        let col = self.column.min(cols.len() - 1);
        let unit = cols[col];
        let dir = if matches!(key, "left" | "up" | "pageup" | "backtab") {
            -1
        } else {
            1
        };
        if matches!(key, "enter" | "space") {
            return Some(Action::Accept);
        }
        if matches!(key, "tab" | "backtab") || (unit != DAY && matches!(key, "left" | "right")) {
            let column = (col as i64 + dir).rem_euclid(cols.len() as i64) as usize;
            return Some(Action::Move(self.cursor, column));
        }
        if unit != DAY {
            if !matches!(key, "up" | "down") {
                return None;
            }
            let delta = if unit == DAY / 2 {
                if self.cursor.rem_euclid(DAY) < DAY / 2 {
                    DAY / 2
                } else {
                    -DAY / 2
                }
            } else {
                unit.max(self.spec.step.unwrap_or(1)) * dir
            };
            let next = self
                .spec
                .nearest(self.spec.kind.from_ms(self.cursor + delta))?;
            return Some(Action::Move(next, col));
        }
        let month = self.spec.kind == Kind::Month;
        let d = match key {
            "pageup" | "pagedown" => return self.page(dir),
            "home" => self.week_start(self.day()),
            "end" => self.week_start(self.day()) + 6,
            "left" | "right" | "up" | "down" if month => shift_month(
                self.day(),
                dir * if matches!(key, "up" | "down") { 3 } else { 1 },
            ),
            "left" | "right" => self.day() + dir * if self.spec.kind == Kind::Week { 7 } else { 1 },
            "up" | "down" => self.day() + 7 * dir,
            _ => return None,
        }
        .clamp(MIN_DAY, MAX_DAY);
        let ms = self
            .at_day(d)
            .unwrap_or_else(|| d * DAY + self.cursor.rem_euclid(DAY));
        Some(Action::Move(ms, 0))
    }

    fn cell(
        &self,
        id: usize,
        label: String,
        width: f32,
        selected: bool,
        action: Option<Action>,
    ) -> gpui::Stateful<Div> {
        let accessible = match id {
            0 => self.cal.text.previous.into(),
            1 => self.cal.text.next.into(),
            99 => self.cal.text.confirm.into(),
            _ => label.clone(),
        };
        let mut cell = div()
            .id(id)
            .role(Role::Button)
            .aria_label(accessible)
            .aria_selected(selected)
            .aria_disabled(action.is_none())
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .w(px(width))
            .h(px(30.))
            .overflow_hidden()
            .child(label);
        if selected {
            cell = cell
                .bg(self.accent)
                .text_color(datetime::on_accent(self.accent))
        }
        if let Some(action) = action {
            let hover = if self.dark { 0x454545 } else { 0xdce9fb };
            cell = cell
                .cursor_pointer()
                .when(!selected, |el| el.hover(move |el| el.bg(rgb(hover))))
                .on_mouse_down(MouseButton::Left, move |_, w, c| act(action, w, c));
        } else {
            cell = cell.opacity(0.35)
        }
        cell
    }

    fn grid(&self) -> Div {
        let (y, m, _) = ymd(self.day());
        let month = self.spec.kind == Kind::Month;
        let title = if month {
            y.to_string()
        } else {
            format!("{} {y}", self.cal.months[m as usize - 1])
        };
        let week = self.spec.kind == Kind::Week;
        let columns = if week { 8 } else { 7 };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(self.cell(0, "‹".into(), 32., false, self.page(-1)))
            .child(title)
            .child(self.cell(1, "›".into(), 32., false, self.page(1)));
        let mut grid = div()
            .flex()
            .flex_col()
            .w(px(38. * columns as f32))
            .child(header);
        let mut cells = div()
            .id("calendar")
            .role(Role::Grid)
            .aria_column_count(if month { 3 } else { columns })
            .flex()
            .flex_col();
        if month {
            for row in 0..4 {
                let mut line = div().id(row as usize).role(Role::Row).flex();
                for col in 0..3 {
                    let i = row * 3 + col;
                    let action = self.at_day(days(y, i + 1, 1)).map(Action::Choose);
                    line = line.child(
                        self.cell(
                            2 + i as usize,
                            self.cal.months[i as usize].into(),
                            88.,
                            i + 1 == m,
                            action,
                        )
                        .role(Role::GridCell)
                        .when(i + 1 == m, |e| e.aria_active_descendant()),
                    );
                }
                cells = cells.child(line);
            }
            return grid.child(cells);
        }
        let first = days(y, m, 1);
        let start = self.week_start(first);
        let mut names = div().flex().text_size(px(11.)).opacity(0.75);
        if week {
            names = names.child(
                div()
                    .flex()
                    .justify_center()
                    .w(px(38.))
                    .child(self.cal.text.placeholders[2]),
            );
        }
        for col in 0..7 {
            names = names.child(
                div()
                    .flex()
                    .justify_center()
                    .w(px(38.))
                    .overflow_hidden()
                    .child(self.cal.weekdays[((self.first_weekday() + col) % 7) as usize]),
            );
        }
        grid = grid.child(names);
        for row in 0..6 {
            let mut line = div().id(row as usize).role(Role::Row).flex();
            if week {
                let monday = start + row * 7;
                if (MIN_DAY..=MAX_DAY).contains(&monday) {
                    let (year, number) = sk_elements::datetime::iso_week(monday);
                    let selected = monday == self.day();
                    let cell = self
                        .cell(
                            50 + row as usize,
                            format!("{number:02}"),
                            38.,
                            selected,
                            self.at_day(monday).map(Action::Choose),
                        )
                        .role(Role::RowHeader)
                        .aria_label(format!("{} {number}, {year}", self.cal.text.labels[2]))
                        .when(selected, |e| e.aria_active_descendant());
                    line = line.child(cell);
                } else {
                    line = line.child(div().w(px(38.)))
                }
            }
            for col in 0..7 {
                let i = row * 7 + col;
                let day = start + i;
                let action = self.at_day(day).map(|ms| {
                    if self.spec.kind == Kind::Local {
                        Action::Move(ms, 1)
                    } else {
                        Action::Choose(ms)
                    }
                });
                let selected = if self.spec.kind == Kind::Week {
                    sk_elements::datetime::monday(day) == self.day()
                } else {
                    day == self.day()
                };
                if !(MIN_DAY..=MAX_DAY).contains(&day) {
                    line = line.child(div().w(px(38.)));
                    continue;
                }
                let (year, month, date) = ymd(day);
                let name = self.cal.months[month as usize - 1];
                let full = match self.cal.order {
                    "mdy" => format!("{name} {date}, {year}"),
                    "ymd" => format!("{year} {name} {date}"),
                    _ => format!("{date} {name} {year}"),
                };
                line = line.child(
                    self.cell(2 + i as usize, date.to_string(), 38., selected, action)
                        .role(Role::GridCell)
                        .aria_label(full)
                        .when(!week && selected && self.column == 0, |e| {
                            e.aria_active_descendant()
                        })
                        .when(month != m && action.is_some(), |e| e.opacity(0.55)),
                );
            }
            cells = cells.child(line);
        }
        grid.child(cells)
    }

    fn times(&self) -> Div {
        let mut columns = div().flex().items_center();
        for (index, unit) in self.cols().into_iter().enumerate().filter(|p| p.1 != DAY) {
            let name = match unit {
                3_600_000 => self.cal.text.labels[4],
                60_000 => self.cal.text.labels[5],
                1000 => self.cal.text.labels[6],
                1 => self.cal.text.labels[8],
                _ => self.cal.text.labels[7],
            };
            let mut column = div()
                .id(("time", index))
                .role(Role::ListBox)
                .aria_label(name)
                .flex()
                .flex_col();
            let count = match unit {
                3_600_000 if self.cal.hour12 => 12,
                3_600_000 => 24,
                _ if unit == DAY / 2 => 2,
                1 => 1000,
                _ => 60,
            };
            let value = self.cursor.div_euclid(unit).rem_euclid(count);
            let step = self.spec.step.unwrap_or(1);
            let stride = if step % unit == 0 && (unit * count) % step == 0 {
                step / unit
            } else {
                1
            };
            let fixed = unit == DAY / 2 || (unit == 3_600_000 && self.cal.hour12);
            let rows = if fixed {
                count
            } else {
                (count / stride).clamp(1, 7)
            };
            let center = rows / 2;
            for row in 0..rows {
                let v = if fixed {
                    row
                } else {
                    (value + (row - center) * stride).rem_euclid(count)
                };
                let candidate = self.cursor + (v - value) * unit;
                let next = self
                    .spec
                    .nearest(candidate)
                    .filter(|n| n.div_euclid(unit) == candidate.div_euclid(unit));
                let label = if unit == DAY / 2 {
                    self.cal.periods[v as usize].to_owned()
                } else if unit == 3_600_000 && self.cal.hour12 && v == 0 {
                    "12".into()
                } else if unit == 1 {
                    format!("{v:03}")
                } else {
                    format!("{v:02}")
                };
                column = column.child(
                    self.cell(
                        100 + index * 12 + row as usize,
                        label,
                        if unit == DAY / 2 { 72. } else { 46. },
                        v == value,
                        next.map(|n| Action::Move(n, index)),
                    )
                    .role(Role::ListBoxOption)
                    .when(self.column == index && v == value, |e| {
                        e.aria_active_descendant()
                    }),
                );
            }
            columns = columns.child(column.when(self.column == index, |el| {
                el.border_b_2().border_color(self.accent)
            }));
        }
        let accept = self.spec.allowed(self.cursor).then_some(Action::Accept);
        div()
            .flex()
            .flex_col()
            .items_center()
            .child(columns)
            .child(self.cell(99, "✓".into(), 80., false, accept))
    }

    pub(crate) fn build(&self, focus: Option<&gpui::FocusHandle>) -> AnyElement {
        let (surface, ink, line) = if self.dark {
            (0x2c2c2c, 0xffffff, 0x535353)
        } else {
            (0xfafafa, 0x202020, 0xcccccc)
        };
        let mut body = div()
            .id("date-picker")
            .role(Role::Dialog)
            .aria_label(self.cal.text.choose)
            .when_some(focus, |e, f| e.track_focus(f))
            .occlude()
            .flex_none()
            .flex()
            .gap(px(8.))
            .p(px(10.))
            .border_1()
            .border_color(rgb(line))
            .bg(rgb(surface))
            .text_color(rgb(ink))
            .rounded(px(10.))
            .font_family(".SystemUIFont")
            .text_size(px(13.))
            .line_height(px(20.));
        if self.spec.kind != Kind::Time {
            body = body.child(self.grid())
        }
        if self.spec.kind.has_time() {
            body = body.child(self.times())
        }
        body.into_any_element()
    }
}
