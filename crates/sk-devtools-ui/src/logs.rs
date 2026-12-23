use super::*;
use gpui::{uniform_list, StyleRefinement, UniformListScrollHandle};
use jiff::{tz::TimeZone, Timestamp};
use sk_devtools_client::{Journal, Saved};
use sk_devtools_proto::console::{split_stack, Cell, Frame, Place, Stack, Table, TableRow};
use sk_elements::{Scrollbar, ScrollbarStyle};
use std::{cell::RefCell, cmp::Ordering, collections::HashMap, ops::Range, rc::Rc};

pub const EDITORS: [(&str, &str); 3] = [
    ("VS Code", "vscode://file/{file}:{line}:{column}"),
    ("Cursor", "cursor://file/{file}:{line}:{column}"),
    ("Windsurf", "windsurf://file/{file}:{line}:{column}"),
];

/// What a table shows until it is expanded.
const TABLE_ROWS: usize = 20;
const TABLE_COLUMNS: usize = 10;
/// Rows of an expanded table on screen; more of them scroll.
const TABLE_VIEW: usize = 24;
const TABLE_ROW: f32 = 21.;
/// Stacks kept resolved; a page that logs more different ones starts over.
const MAX_STACKS: usize = 500;

#[derive(Clone, Debug)]
pub enum LogOp {
    Group(u64),
    /// Where a warning or an error was logged.
    Stack(u64),
    /// The frames of the runtime and the engine.
    Internal(u64),
    Rows(u64),
    Sort(u64, usize),
    /// In Sources, if the file is one of the app's.
    Show(Place),
    /// In a person's own editor.
    Open(Place),
    Editor(String),
}

#[derive(Default)]
pub struct LogsView {
    /// Lines whose group or call stack is not as it first shows.
    flipped: HashSet<u64>,
    internal: HashSet<u64>,
    all_rows: HashSet<u64>,
    sorts: HashMap<u64, (usize, bool)>,
    drawn: RefCell<HashMap<u64, Rc<Drawn>>>,
    /// By stack text; `None` until the app answers.
    stacks: HashMap<String, Option<Vec<Frame>>>,
    journal: Option<Journal>,
    run: u64,
}

/// How a table is drawn, worked out once for each order of its rows.
struct Drawn {
    order: Vec<usize>,
    /// Of the index and then of each column.
    widths: Vec<Pixels>,
    scroll: UniformListScrollHandle,
}

impl LogsView {
    fn forget_lines(&mut self) {
        self.flipped.clear();
        self.internal.clear();
        self.all_rows.clear();
        self.sorts.clear();
        self.drawn.get_mut().clear();
    }
    fn drawn(&self, seq: u64, table: &Table) -> Rc<Drawn> {
        let mut drawn = self.drawn.borrow_mut();
        if let Some(known) = drawn.get(&seq) {
            return known.clone();
        }
        if drawn.len() >= 200 {
            drawn.clear()
        }
        let width = |name: &str, cells: &mut dyn Iterator<Item = &str>| {
            let widest = cells.map(|c| c.chars().count()).max().unwrap_or_default();
            let widest = widest.max(name.chars().count() + 2);
            px((widest as f32 * 7. + 18.).clamp(56., 340.))
        };
        let index = width("(index)", &mut table.rows.iter().map(|r| r.index.as_str()));
        let columns = table.columns.iter().enumerate().map(|(i, name)| {
            let cells = table.rows.iter().filter_map(|r| r.cells.get(i)?.as_ref());
            width(name, &mut cells.map(|c| c.text.as_str()))
        });
        let new = Rc::new(Drawn {
            order: sorted(table, self.sorts.get(&seq).copied()),
            widths: std::iter::once(index).chain(columns).collect(),
            scroll: UniformListScrollHandle::new(),
        });
        drawn.insert(seq, new.clone());
        new
    }
}

pub fn editor_url(template: &str, place: &Place) -> String {
    let mut file = String::new();
    for b in place.file.trim_start_matches('/').bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => file.push(b as char),
            b'/' | b':' | b'-' | b'_' | b'.' | b'~' => file.push(b as char),
            b'\\' => file.push('/'),
            _ => file.push_str(&format!("%{b:02X}")),
        }
    }
    template
        .replace("{line}", &place.line.to_string())
        .replace("{column}", &place.column.to_string())
        .replace("{file}", &file)
}

/// The frames of an error that end its text.
fn own_stack(line: &LogEntry) -> Option<(&str, &str)> {
    let (message, frames) = split_stack(&line.text);
    (!frames.is_empty()).then(|| (message, line.text[message.len()..].trim()))
}

fn stack_open(line: &LogEntry) -> bool {
    // Only `console.trace` logs a stack at this level, and showing it is its point.
    line.kind == "log"
}

fn module(url: &str) -> &str {
    url.strip_prefix("sk://dev/")
        .and_then(|rest| rest.split_once('/'))
        .map_or(url, |(_, id)| id)
}

fn location(frame: &Frame) -> String {
    let Some(url) = frame.url.as_deref().map(module) else {
        return "native code".into();
    };
    match &frame.original {
        None => format!("{url}:{}:{}", frame.line, frame.column),
        Some(p) => {
            let file = if p.file.ends_with(url) { url } else { &p.file };
            format!("{file}:{}:{}", p.line, p.column)
        }
    }
}

fn number(cell: &Cell) -> Option<f64> {
    matches!(cell.kind.as_str(), "number" | "bigint")
        .then(|| cell.text.trim_end_matches('n').parse().ok())
        .flatten()
}

/// Numbers before text; a row without the value stays last either way.
fn order(a: Option<&Cell>, b: Option<&Cell>, descending: bool) -> Ordering {
    let (Some(a), Some(b)) = (a, b) else {
        return a.is_none().cmp(&b.is_none());
    };
    let order = match (number(a), number(b)) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        (a, b) if a.is_some() != b.is_some() => b.is_some().cmp(&a.is_some()),
        _ => a.text.to_lowercase().cmp(&b.text.to_lowercase()),
    };
    if descending {
        order.reverse()
    } else {
        order
    }
}

/// The places of the rows as sorted by a column; column 0 is the index.
pub fn sorted(table: &Table, sort: Option<(usize, bool)>) -> Vec<usize> {
    let mut rows: Vec<_> = (0..table.rows.len()).collect();
    if let Some((column, descending)) = sort {
        let index = |row: &TableRow| Cell {
            kind: if row.index.parse::<f64>().is_ok() {
                "number".into()
            } else {
                "string".into()
            },
            text: row.index.clone(),
        };
        rows.sort_by(|a, b| {
            let (a, b) = (&table.rows[*a], &table.rows[*b]);
            match column.checked_sub(1) {
                None => order(Some(&index(a)), Some(&index(b)), descending),
                Some(i) => {
                    let cell = |row: &'_ TableRow| row.cells.get(i).cloned().flatten();
                    order(cell(a).as_ref(), cell(b).as_ref(), descending)
                }
            }
        });
    }
    rows
}

fn stamp(line: &LogEntry) -> String {
    line.time
        .and_then(clock)
        .unwrap_or_else(|| format!("+{:.3} s", line.at as f64 / 1000.))
}

/// The local time of day, to the millisecond.
pub fn clock(ms: f64) -> Option<String> {
    let t = Timestamp::from_millisecond(ms as i64).ok()?;
    Some(
        t.to_zoned(TimeZone::system())
            .strftime("%H:%M:%S%.3f")
            .to_string(),
    )
}

impl Inspector {
    pub fn lines(&self) -> Vec<&LogEntry> {
        let searching = !self.level.is_empty() || !self.filter.is_empty();
        // The depth of the closed group each source is in.
        let mut closed: HashMap<&str, u32> = HashMap::new();
        self.model
            .logs
            .iter()
            .filter(|l| {
                let source = l.source.as_str();
                if let Some(depth) = l.depth {
                    if closed.get(source).is_some_and(|d| depth > *d) {
                        return false;
                    }
                    closed.remove(source);
                    if l.group.is_some() && !searching && !self.group_open(l) {
                        closed.insert(source, depth);
                    }
                } else if l.kind == "reload" {
                    closed.clear()
                }
                (self.level.is_empty()
                    || l.kind == self.level
                    || (self.level == "error" && l.kind == "exception"))
                    && (self.source.is_empty() || l.source == self.source)
                    && (self.filter.is_empty() || l.text.to_lowercase().contains(&self.filter))
            })
            .collect()
    }
    pub fn group_open(&self, line: &LogEntry) -> bool {
        (line.group.as_deref() != Some("collapsed")) ^ self.logs.flipped.contains(&line.seq)
    }

    /// Takes over the log of the app process that just answered; `kept` is what this window showed.
    pub fn connect_logs(&mut self, mut kept: Model) {
        let run = self.target.started.unwrap_or(self.target.pid);
        let same = std::mem::replace(&mut self.logs.run, run) == run;
        self.logs.stacks.clear();
        if !same {
            self.logs.forget_lines()
        }
        self.model.preserve = self.settings.preserve_log;
        if !self.settings.preserve_log {
            return;
        }
        if same {
            self.model.next_log = kept.next_log;
            self.model.logs = std::mem::take(&mut kept.logs);
            return;
        }
        let saved = self.open_journal();
        let earlier = if kept.logs.is_empty() {
            saved.earlier
        } else {
            kept.logs.into()
        };
        if !earlier.is_empty() {
            // The new process counts its lines from the start.
            for mut entry in earlier {
                entry.seq = self.next_local();
                self.model.log(entry);
            }
            let seq = self.next_local();
            self.model.log(LogEntry {
                seq,
                source: "main".into(),
                time: saved.run.first().map_or_else(now, |l| l.time),
                kind: "reload".into(),
                text: format!("App started (process {})", self.target.pid),
                ..LogEntry::default()
            });
        }
        // The app sends again what it still has, which starts at or before the end of these.
        for entry in saved.run {
            self.resolve(&entry);
            self.model.next_log = entry.seq + 1;
            self.model.log(entry);
        }
    }
    fn open_journal(&mut self) -> Saved {
        let (journal, saved) = Journal::open(self.client.slot(), &self.target).unzip();
        self.logs.journal = journal;
        saved.unwrap_or_default()
    }
    pub fn next_local(&mut self) -> u64 {
        let seq = self.local_seq;
        self.local_seq -= 1;
        seq
    }
    /// Keeps lines that just came and asks where their stacks point.
    pub fn logged(&mut self, seqs: std::ops::Range<u64>) {
        let new: Vec<_> = self
            .model
            .logs
            .iter()
            .filter(|l| seqs.contains(&l.seq))
            .cloned()
            .collect();
        if let Some(journal) = &mut self.logs.journal {
            journal.append(&new)
        }
        for line in &new {
            self.resolve(line)
        }
    }
    fn resolve(&mut self, line: &LogEntry) {
        if !self.target.has("stack") {
            return;
        }
        let own = own_stack(line).map(|(_, stack)| stack);
        for text in own.into_iter().chain(line.stack.as_deref()) {
            if self.logs.stacks.contains_key(text) {
                continue;
            }
            if self.logs.stacks.len() >= MAX_STACKS {
                self.logs.stacks.clear()
            }
            self.logs.stacks.insert(text.to_owned(), None);
            self.client.request(json!({"cmd":"stack","text":text}))
        }
    }
    pub fn stack_reply(&mut self, req: &Value, data: Value) {
        if let (Some(text), Ok(stack)) =
            (req["text"].as_str(), serde_json::from_value::<Stack>(data))
        {
            self.stick_logs();
            self.logs.stacks.insert(text.to_owned(), Some(stack.frames));
        }
    }
    fn frames_of(&self, text: &str) -> Vec<Frame> {
        match self.logs.stacks.get(text) {
            Some(Some(frames)) => frames.clone(),
            _ => text.lines().filter_map(Frame::parse).collect(),
        }
    }

    /// Where a frame under a line is in the source, for tests and agents.
    pub fn frame_place(&self, seq: u64, i: usize) -> Option<Place> {
        let line = self.lines().into_iter().find(|line| line.seq == seq)?;
        let own = own_stack(line).map(|(_, stack)| stack);
        let text = own.or(line.stack.as_deref())?;
        self.frames_of(text).into_iter().nth(i)?.original
    }

    pub fn clear_logs(&mut self) {
        self.model.logs.clear();
        self.selection = Selection::default();
        self.objects.clear();
        self.errors[1] = None;
        self.logs.forget_lines();
        if self.logs.journal.is_some() {
            Journal::remove(self.client.slot());
            self.open_journal();
        }
    }
    pub fn preserve_log(&mut self, on: bool) {
        self.settings.preserve_log = on;
        self.settings.save();
        self.model.preserve = on;
        if on && self.version > 0 {
            Journal::remove(self.client.slot());
            self.open_journal();
            if let Some(journal) = &mut self.logs.journal {
                journal.append(&self.model.logs)
            }
        } else if self.logs.journal.take().is_some() {
            Journal::remove(self.client.slot())
        }
    }
    pub fn log_op(&mut self, op: LogOp, cx: &mut Context<Self>) {
        let flip = |set: &mut HashSet<u64>, seq| {
            if !set.remove(&seq) {
                set.insert(seq);
            }
        };
        match op {
            LogOp::Group(seq) | LogOp::Stack(seq) => flip(&mut self.logs.flipped, seq),
            LogOp::Internal(seq) => flip(&mut self.logs.internal, seq),
            LogOp::Rows(seq) => flip(&mut self.logs.all_rows, seq),
            LogOp::Sort(seq, column) => {
                match self.logs.sorts.get(&seq) {
                    Some((c, false)) if *c == column => self.logs.sorts.insert(seq, (column, true)),
                    Some((c, true)) if *c == column => self.logs.sorts.remove(&seq),
                    _ => self.logs.sorts.insert(seq, (column, false)),
                };
                self.logs.drawn.get_mut().remove(&seq);
            }
            LogOp::Show(place) | LogOp::Open(place) => {
                cx.open_url(&editor_url(&self.settings.editor, &place))
            }
            LogOp::Editor(template) => {
                if template.contains("{file}") && template.contains("://") {
                    self.errors[5] = None;
                    self.settings.editor = template;
                    self.settings.save()
                } else {
                    self.errors[5] = Some(
                        "Enter an editor URL with {file} in it, for example vscode://file/{file}:{line}:{column}.".into(),
                    )
                }
            }
        }
    }

    pub fn logs_state(&self) -> Value {
        let mut lines = serde_json::Map::new();
        for line in self.lines() {
            let mut state = json!({});
            let own = own_stack(line).map(|(_, stack)| stack);
            for (key, text) in [("stack", own), ("caller", line.stack.as_deref())] {
                if let Some(text) = text {
                    let frames = self.frames_of(text);
                    state[key] = frames
                        .iter()
                        .map(|f| {
                            json!({
                                "function": f.function, "at": location(f), "internal": f.internal,
                                "url": f.original.as_ref().map(|p| editor_url(&self.settings.editor, p)),
                            })
                        })
                        .collect();
                }
            }
            if line.group.is_some() {
                state["open"] = self.group_open(line).into()
            } else if line.stack.is_some() {
                state["open"] = self.call_open(line).into()
            }
            if let Some(table) = &line.table {
                let rows = &self.logs.drawn(line.seq, table).order;
                state["rows"] = rows.iter().map(|i| table.rows[*i].index.clone()).collect();
            }
            if state != json!({}) {
                lines.insert(line.seq.to_string(), state);
            }
        }
        json!({
            "timestamps": self.settings.timestamps, "preserve": self.settings.preserve_log,
            "editor": self.settings.editor, "lines": lines,
        })
    }

    fn call_open(&self, line: &LogEntry) -> bool {
        stack_open(line) ^ self.logs.flipped.contains(&line.seq)
    }

    fn source_link(
        &self,
        id: String,
        label: String,
        place: &Place,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let copy = format!("{}:{}:{}", place.file, place.line, place.column);
        let open = place.clone();
        self.tip(
            self.clickable(id.into(), Action::Log(LogOp::Show(place.clone())), cx)
                .role(Role::Link)
                .aria_label(SharedString::from(format!("Open {label}")))
                .rounded(px(2.))
                .text_color(t.accent)
                .hover(|s: StyleRefinement| s.underline())
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        v.mouse = (f32::from(e.position.x), f32::from(e.position.y));
                        let items = vec![
                            (
                                "Open in Sources".into(),
                                Action::Log(LogOp::Show(open.clone())),
                            ),
                            (
                                "Open in editor".into(),
                                Action::Log(LogOp::Open(open.clone())),
                            ),
                            ("Copy location".into(), Action::CopyText(copy.clone())),
                        ];
                        v.act(Action::RowMenu(items), w, cx)
                    }),
                )
                .child(self.selectable(label).on_button()),
            format!("{}:{}", place.file, place.line),
        )
    }

    fn frames(&self, seq: u64, key: &str, text: &str, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let frames = self.frames_of(text);
        let internal = frames.iter().filter(|f| f.internal).count();
        let folds = internal > 0 && internal < frames.len();
        let all = !folds || self.logs.internal.contains(&seq);
        let mut out = column().w_full().pl(px(12.));
        for (i, frame) in frames.iter().enumerate() {
            if frame.internal && !all {
                continue;
            }
            let label = location(frame);
            out = out.child(
                row()
                    .min_h(px(18.))
                    .gap(px(6.))
                    .flex_wrap()
                    .text_color(if frame.internal { t.subtle } else { t.muted })
                    .child(self.selectable(format!(
                        "at {}",
                        frame.function.as_deref().unwrap_or("(anonymous)")
                    )))
                    .child(match &frame.original {
                        Some(place) => self
                            .source_link(format!("frame-{key}-{seq}-{i}"), label, place, cx)
                            .into_any_element(),
                        None => div()
                            .min_w_0()
                            .text_color(t.subtle)
                            .child(self.selectable(label))
                            .into_any_element(),
                    }),
            );
        }
        if folds {
            out = out.child(self.more(
                if all {
                    "Hide internal frames".into()
                } else {
                    format!(
                        "Show {internal} internal frame{}",
                        if internal == 1 { "" } else { "s" }
                    )
                },
                LogOp::Internal(seq),
                cx,
            ))
        }
        if !self.target.has("stack") && frames.iter().any(|f| f.url.is_some()) {
            out = out.child(
                div()
                    .font_family(t.ui)
                    .text_color(t.subtle)
                    .child("Source links are unavailable: the app runs an older Skathi."),
            )
        }
        out
    }
    fn more(&self, label: String, op: LogOp, cx: &Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        self.clickable(
            SharedString::from(format!("more-{op:?}")),
            Action::Log(op),
            cx,
        )
        .self_start()
        .min_h(px(18.))
        .font_family(t.ui)
        .text_size(px(11.))
        .text_color(t.muted)
        .hover(move |s| s.text_color(t.text))
        .child(label)
    }
    fn table_cell(&self, width: Pixels, first: bool) -> Div {
        div()
            .w(width)
            .flex_none()
            .h_full()
            .px_2()
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .when(!first, |c| c.border_l_1().border_color(self.theme.border))
    }
    fn table_rows(
        &self,
        table: &Table,
        at: &Drawn,
        columns: usize,
        rows: Range<usize>,
    ) -> Vec<Div> {
        let t = self.theme;
        let entries = at.order.get(rows).unwrap_or_default().iter();
        entries
            .map(|i| {
                let entry = &table.rows[*i];
                let index = self
                    .table_cell(at.widths[0], true)
                    .text_color(t.muted)
                    .child(self.selectable(entry.index.clone()));
                let cells = entry.cells.iter().take(columns).zip(&at.widths[1..]);
                row()
                    .h(px(TABLE_ROW))
                    .border_t_1()
                    .border_color(t.border)
                    .child(index)
                    .children(cells.map(|(value, width)| {
                        let slot = self.table_cell(*width, false);
                        let Some(value) = value else { return slot };
                        slot.text_color(match value.kind.as_str() {
                            "string" => t.string,
                            "number" | "bigint" => t.number,
                            "boolean" | "function" | "symbol" => t.keyword,
                            "null" | "undefined" => t.subtle,
                            _ => t.text,
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(self.selectable(value.text.clone())),
                        )
                    }))
            })
            .collect()
    }
    fn table(&self, seq: u64, table: &Table, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let sort = self.logs.sorts.get(&seq).copied();
        let at = self.logs.drawn(seq, table);
        let all = self.logs.all_rows.contains(&seq);
        let (rows, columns) = (table.rows.len(), table.columns.len());
        let (shown, across) = if all {
            (rows, columns)
        } else {
            (rows.min(TABLE_ROWS), columns.min(TABLE_COLUMNS))
        };
        let headers = std::iter::once("(index)").chain(table.columns.iter().map(String::as_str));
        let head = row()
            .h(px(22.))
            .bg(t.bar)
            .children(headers.take(across + 1).enumerate().map(|(i, name)| {
                let direction = sort.filter(|(c, _)| *c == i).map(|(_, down)| down);
                self.table_cell(at.widths[i], i == 0).px_0().child(
                    self.clickable(
                        SharedString::from(format!("table-{seq}-{i}")),
                        Action::Log(LogOp::Sort(seq, i)),
                        cx,
                    )
                    .aria_label(SharedString::from(format!("Sort by {name}")))
                    .size_full()
                    .px(px(7.))
                    .gap_1()
                    .rounded(px(0.))
                    .font_family(t.ui)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if direction.is_some() { t.text } else { t.muted })
                    .hover(move |s| s.bg(t.hover))
                    .child(div().min_w_0().truncate().child(name.to_string()))
                    .when_some(direction, |c, down| {
                        c.child(
                            icon(if down { Icon::ArrowDown } else { Icon::ArrowUp })
                                .size(px(12.))
                                .text_color(t.accent),
                        )
                    }),
                )
            }));
        let scrolls = shown > TABLE_VIEW;
        let body = if scrolls {
            let list = uniform_list(
                ("table-rows", seq),
                shown,
                cx.processor(move |v, range: Range<usize>, _, _| {
                    let line = v.model.logs.iter().find(|l| l.seq == seq);
                    let Some(table) = line.and_then(|l| l.table.as_ref()) else {
                        return vec![];
                    };
                    v.table_rows(table, &v.logs.drawn(seq, table), across, range)
                }),
            );
            list.h(px(TABLE_ROW * TABLE_VIEW as f32))
                .w_full()
                .track_scroll(&at.scroll)
                .into_any_element()
        } else {
            column()
                .children(self.table_rows(table, &at, across, 0..shown))
                .into_any_element()
        };
        let handle = self.scrolls.get(format!("table-{seq}"));
        let grid = div()
            .id(("table", seq))
            .max_w_full()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&handle)
            .border_1()
            .border_color(t.border)
            .rounded(px(3.))
            .child(
                column()
                    .w(at.widths[..=across].iter().copied().sum::<Pixels>())
                    .child(head)
                    .child(body),
            );
        let folds = rows > TABLE_ROWS || columns > TABLE_COLUMNS;
        column()
            .w_full()
            .items_start()
            .py(px(2.))
            .gap(px(2.))
            .child(
                div()
                    .relative()
                    .max_w_full()
                    .child(grid)
                    .when(scrolls, |d| {
                        d.child(Scrollbar::new(
                            SharedString::from(format!("scroll-table-{seq}")),
                            at.scroll.0.borrow().base_handle.clone(),
                            ScrollbarStyle::from_text_color(t.muted).thin(),
                        ))
                    }),
            )
            .when(folds, |c| {
                let label = match (rows > TABLE_ROWS, columns > TABLE_COLUMNS) {
                    _ if all => "Show less".to_owned(),
                    (true, true) => format!("Show all {rows} rows and {columns} columns"),
                    (true, false) => format!("Show all {rows} rows"),
                    _ => format!("Show all {columns} columns"),
                };
                c.child(self.more(label, LogOp::Rows(seq), cx))
            })
            .when(table.total > rows, |c| {
                c.child(
                    div()
                        .font_family(t.ui)
                        .text_color(t.muted)
                        .child(format!("The first {rows} of {} rows", table.total)),
                )
            })
    }

    pub fn log_time(&self, line: &LogEntry) -> Option<Div> {
        let t = self.theme;
        self.settings.timestamps.then(|| {
            div()
                .flex_none()
                .min_w(px(88.))
                .text_color(t.subtle)
                .child(self.selectable(stamp(line)))
        })
    }
    /// The app frame a warning or an error was logged from.
    pub fn log_origin(&self, line: &LogEntry, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let frames = self.logs.stacks.get(line.stack.as_deref()?)?.as_ref()?;
        let place = frames.iter().find_map(|f| f.original.as_ref())?;
        let file = place.file.rsplit(['/', '\\']).next().unwrap_or_default();
        let label = format!("{file}:{}", place.line);
        Some(
            self.source_link(format!("origin-{}", line.seq), label, place, cx)
                .flex_none()
                .text_size(px(11.)),
        )
    }
    fn disclosure(
        &self,
        open: bool,
        label: &'static str,
        op: LogOp,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        self.clickable(
            SharedString::from(format!("disclose-{op:?}")),
            Action::Log(op),
            cx,
        )
        .aria_label(label)
        .aria_expanded(open)
        .size(px(18.))
        .flex_none()
        .justify_center()
        .rounded(px(3.))
        .border_0()
        .text_color(t.muted)
        .hover(move |s| s.bg(t.hover).text_color(t.text))
        .child(
            icon(if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            })
            .size(px(12.)),
        )
    }
    /// A line of the console, with the group, stack and table that belong to it.
    pub fn log_body(&self, line: &LogEntry, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let mut body = row().flex_1().min_w_0().items_start();
        for _ in 0..line.depth.unwrap_or_default().min(16) {
            body = body.child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .self_stretch()
                    .border_l_1()
                    .border_color(t.strong),
            )
        }
        if line.group.is_some() {
            let open = self.group_open(line);
            let label = if open {
                "Collapse group"
            } else {
                "Expand group"
            };
            body = body
                .child(self.disclosure(open, label, LogOp::Group(line.seq), cx))
                .font_weight(FontWeight::SEMIBOLD);
        } else if line.stack.is_some() {
            let open = self.call_open(line);
            let label = if open { "Hide stack" } else { "Show stack" };
            body = body.child(self.disclosure(open, label, LogOp::Stack(line.seq), cx));
        }
        let own = own_stack(line);
        let mut content = column().flex_1();
        content = match (&line.table, own) {
            (Some(table), _) => content.child(self.table(line.seq, table, cx)),
            (None, None) => content.child(self.preview(line, cx)),
            (None, Some((message, stack))) => content
                .child(self.preview(
                    &LogEntry {
                        text: message.to_owned(),
                        ..line.clone()
                    },
                    cx,
                ))
                .child(self.frames(line.seq, "own", stack, cx)),
        };
        if let Some(stack) = line.stack.as_deref().filter(|_| self.call_open(line)) {
            content = content
                .when(own.is_some(), |c| {
                    c.child(
                        div()
                            .font_family(t.ui)
                            .text_color(t.subtle)
                            .child("Logged from"),
                    )
                })
                .child(self.frames(line.seq, "call", stack, cx))
        }
        body.child(content)
    }
    pub fn editor_row(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let current = self.settings.editor.as_str();
        let custom = !EDITORS.iter().any(|(_, url)| *url == current);
        let mut chips = row().gap_1();
        for (name, url) in EDITORS {
            let action = Action::Log(LogOp::Editor(url.into()));
            chips = chips.child(self.chip(name, url == current, action, cx));
        }
        row()
            .px_3()
            .py(px(10.))
            .gap_4()
            .child(
                column()
                    .flex_1()
                    .gap(px(2.))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Editor"))
                    .child(div().text_color(t.muted).child(
                        "Opens the source files that stack traces link to. A custom editor is a URL with {file}, {line} and {column} in it.",
                    )),
            )
            .child(chips.child(self.chip(
                if custom { "Custom ✓" } else { "Custom…" },
                custom,
                Action::Prompt(
                    "Editor URL · {file}, {line} and {column} are filled in",
                    json!({"cmd":"editor"}),
                    current.to_owned(),
                ),
                cx,
            )))
    }
}

pub fn now() -> Option<f64> {
    Some(Timestamp::now().as_millisecond() as f64)
}
