//! Heap snapshots in the Memory panel. The app only captures; the inspector transfers the snapshot
//! and works on it on background threads.
use super::*;
use base64::Engine;
use sk_devtools_client::{
    heap::{Filter, Graph},
    Failure,
};
use sk_devtools_proto::heap::{Group, Object, Path, Retainers, Snapshot};
use std::sync::Arc;

const SHOTS: usize = 8;
const GROUPS: usize = 300;
const OBJECTS: usize = 100;
const PATHS: usize = 12;
const TOO_OLD: &str = "The app runs a version of Skathi that cannot take them.";

#[derive(Clone, Debug)]
pub enum HeapOp {
    Show(bool),
    Take,
    Source(String),
    Current(usize),
    Base(Option<usize>),
    Detached(bool),
    Engine,
    Sort(usize),
    Expand(String),
    Object(u32),
    Path(usize),
    CloseObject,
    Delete,
}

struct Shot {
    number: usize,
    meta: Snapshot,
    /// Which connection it came from: node ids mean nothing in another process.
    session: u64,
    graph: Arc<Graph>,
}
impl Shot {
    fn comparable(&self, other: &Shot) -> bool {
        self.number != other.number
            && (self.session, &self.meta.source, self.meta.epoch)
                == (other.session, &other.meta.source, other.meta.epoch)
    }
}

enum Stage {
    Capturing,
    Reading { meta: Snapshot, data: Vec<u8> },
    Analysing,
}

#[derive(Default)]
pub struct HeapView {
    pub open: bool,
    pub filter: String,
    /// Why this app cannot take snapshots.
    unavailable: Option<String>,
    source: String,
    stage: Option<Stage>,
    /// Tells the replies to the running capture from those to an abandoned one.
    capture: u64,
    session: u64,
    taken: usize,
    shots: Vec<Shot>,
    current: usize,
    base: Option<usize>,
    detached: bool,
    engine: bool,
    sort: Option<(usize, bool)>,
    /// Raised for each computation, so that a late result is dropped.
    revision: u64,
    computing: bool,
    groups: Vec<Group>,
    expanded: Option<String>,
    objects: (Vec<Object>, usize),
    selected: Option<Retainers>,
    paths: HashSet<usize>,
}

impl HeapView {
    pub fn close_object(&mut self) -> bool {
        self.selected.take().is_some()
    }
}

struct Column {
    name: &'static str,
    width: f32,
    value: fn(&Group) -> f64,
    text: fn(f64) -> String,
}

fn number(n: f64) -> String {
    let digits = format!("{:.0}", n.abs());
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{202f}')
        }
        out.push(c)
    }
    out
}
fn signed(n: f64, text: String) -> String {
    let sign = match n {
        n if n > 0. => "+",
        n if n < 0. => "−",
        _ => "",
    };
    format!("{sign}{text}")
}

const ALL: &[Column] = &[
    Column {
        name: "Objects",
        width: 96.,
        value: |g| g.count,
        text: number,
    },
    Column {
        name: "Shallow size",
        width: 104.,
        value: |g| g.size,
        text: bytes,
    },
    Column {
        name: "Retained size",
        width: 112.,
        value: |g| g.retained,
        text: bytes,
    },
];
const COMPARED: &[Column] = &[
    Column {
        name: "New",
        width: 80.,
        value: |g| g.change.map_or(0., |c| c.added),
        text: number,
    },
    Column {
        name: "Deleted",
        width: 80.,
        value: |g| g.change.map_or(0., |c| c.removed),
        text: number,
    },
    Column {
        name: "Δ Objects",
        width: 88.,
        value: |g| g.change.map_or(0., |c| c.added - c.removed),
        text: |n| signed(n, number(n)),
    },
    Column {
        name: "Δ Size",
        width: 96.,
        value: |g| g.change.map_or(0., |c| c.added_size - c.removed_size),
        text: |n| signed(n, bytes(n.abs())),
    },
    Column {
        name: "Retained size",
        width: 112.,
        value: |g| g.retained,
        text: bytes,
    },
];

/// The way to an object as an expression, such as `Window.cache[3]`.
fn expression(path: &Path) -> String {
    let mut out = String::new();
    let mut steps = path.steps.iter().rev().peekable();
    if steps.peek().is_some_and(|s| s.node == 0) {
        steps.next();
    }
    let mut named = false;
    for step in steps {
        if !named {
            if !out.is_empty() {
                out += " › ";
            }
            out += &step.name;
        }
        named = step.edge.starts_with(['.', '[']);
        if named {
            out += &step.edge
        } else if !step.edge.is_empty() {
            out += &format!(" › {}", step.edge);
            named = true
        }
    }
    if out.is_empty() {
        out += "The engine"
    }
    out
}

impl Inspector {
    pub fn heap_state(&self) -> Value {
        let h = &self.heap;
        json!({
            "open": h.open, "source": h.source, "unavailable": h.unavailable,
            "busy": h.stage.is_some() || h.computing,
            "shots": h.shots.iter().map(|s| json!({
                "source": s.meta.source, "pauseMs": s.meta.pause_ms, "bytes": s.meta.bytes,
                "objects": s.graph.objects(), "size": s.graph.size(), "detached": s.graph.detached(),
            })).collect::<Vec<_>>(),
            "current": h.current, "base": h.base,
            "groups": self.heap_groups().iter().take(GROUPS).collect::<Vec<_>>(),
            "expanded": h.expanded, "objects": h.objects.0, "total": h.objects.1,
            "selected": h.selected.as_ref().map(|r| r.object.node),
            "paths": h.selected.iter().flat_map(|r| &r.paths).map(expression).collect::<Vec<_>>(),
        })
    }
    pub fn heap_load(&mut self) {
        if self.version >= 2 && !self.mini_aot() {
            self.client.request(json!({"cmd":"heap","op":"list"}))
        }
    }
    /// The connection ended or a new one began: no reply to an earlier request arrives any more.
    pub fn heap_reset(&mut self) {
        self.heap.unavailable = if self.mini_aot() {
            Some(sk_devtools_proto::MINI_NO_HEAP.into())
        } else {
            (self.version < 2).then(|| TOO_OLD.into())
        };
        self.heap.session += 1;
        self.heap.capture += 1;
        if self.heap.stage.take().is_some() {
            self.errors[4] = Some("The app disconnected before the snapshot arrived.".into())
        }
    }
    fn heap_source(&self) -> &str {
        match self.heap.source.as_str() {
            "" => "main",
            source => source,
        }
    }
    fn heap_request(&self, mut req: Value) {
        req["cmd"] = "heap".into();
        req["capture"] = self.heap.capture.into();
        self.client.request(req)
    }

    pub fn heap_op(&mut self, op: HeapOp, cx: &mut Context<Self>) {
        let h = &mut self.heap;
        match op {
            HeapOp::Show(open) => {
                h.open = open;
                h.filter.clear();
                self.search = false;
                if self.panel != 4 {
                    self.panel = 4;
                    self.settings_open = false;
                    self.load_panel()
                }
            }
            HeapOp::Source(source) => h.source = source,
            HeapOp::Take => {
                if h.stage.is_some() || h.unavailable.is_some() || self.offline.is_some() {
                    return;
                }
                h.capture += 1;
                h.stage = Some(Stage::Capturing);
                self.errors[4] = None;
                self.heap_request(json!({"op":"take","source":self.heap_source()}))
            }
            HeapOp::Current(i) => {
                if i < h.shots.len() {
                    h.current = i;
                    h.base = None;
                    self.heap_compute(cx)
                }
            }
            HeapOp::Base(base) => {
                h.base = base.filter(|&b| {
                    let shots = &h.shots;
                    b < shots.len() && shots[b].comparable(&shots[h.current])
                });
                h.detached = false;
                h.sort = None;
                self.heap_compute(cx)
            }
            HeapOp::Detached(detached) => {
                h.detached = detached;
                h.base = None;
                h.sort = None;
                self.heap_compute(cx)
            }
            HeapOp::Engine => h.engine = !h.engine,
            HeapOp::Sort(i) => {
                let (at, down) = self.heap_sort();
                self.heap.sort = Some((i, at != i || !down))
            }
            HeapOp::Expand(name) => {
                h.objects = Default::default();
                if h.expanded.as_ref() == Some(&name) {
                    h.expanded = None;
                } else {
                    h.expanded = Some(name.clone());
                    self.heap_objects(name, cx)
                }
            }
            HeapOp::Object(node) => {
                let Some(graph) = self.heap_shot().map(|s| s.graph.clone()) else {
                    return;
                };
                self.heap_task(
                    cx,
                    move || graph.retainers(node, PATHS),
                    |h, found| {
                        h.selected = found;
                        h.paths = HashSet::from([0])
                    },
                )
            }
            HeapOp::Path(i) => {
                if !h.paths.remove(&i) {
                    h.paths.insert(i);
                }
            }
            HeapOp::CloseObject => {
                h.close_object();
            }
            HeapOp::Delete => {
                h.shots.clear();
                (h.current, h.base) = (0, None);
                h.detached = false;
                self.heap_compute(cx);
                if self.offline.is_none()
                    && self.heap.stage.is_none()
                    && self.heap.unavailable.is_none()
                {
                    self.heap_request(json!({"op":"clear"}))
                }
            }
        }
    }

    fn heap_shot(&self) -> Option<&Shot> {
        self.heap.shots.get(self.heap.current)
    }
    fn heap_sort(&self) -> (usize, bool) {
        // Retained size; what grew most in a comparison.
        self.heap
            .sort
            .unwrap_or((if self.heap.base.is_some() { 4 } else { 3 }, true))
    }
    /// Runs `work` off the UI thread and applies its result unless the view has moved on.
    fn heap_task<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> T + Send + 'static,
        apply: impl FnOnce(&mut HeapView, T) + 'static,
    ) {
        let revision = self.heap.revision;
        let task = cx.background_spawn(async move { work() });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |v, cx| {
                if v.heap.revision == revision {
                    apply(&mut v.heap, result);
                    cx.notify()
                }
            });
        })
        .detach();
    }
    fn heap_compute(&mut self, cx: &mut Context<Self>) {
        let h = &mut self.heap;
        h.revision += 1;
        h.groups.clear();
        h.expanded = None;
        h.objects = Default::default();
        h.selected = None;
        h.computing = false;
        let graph = |i: usize| h.shots.get(i).map(|s| s.graph.clone());
        let Some(current) = graph(h.current) else {
            return;
        };
        let (base, detached) = (h.base.and_then(graph), h.detached);
        h.computing = true;
        self.heap_task(
            cx,
            move || match detached {
                true => current.detached_groups(),
                false => current.summary(base.as_deref()),
            },
            |h, groups| {
                h.groups = groups;
                h.computing = false
            },
        )
    }
    fn heap_objects(&mut self, name: String, cx: &mut Context<Self>) {
        let h = &self.heap;
        let graph = |i: usize| h.shots.get(i).map(|s| s.graph.clone());
        let Some(current) = graph(h.current) else {
            return;
        };
        let (base, detached) = (h.base.and_then(graph), h.detached);
        let wanted = Some(name.clone());
        self.heap_task(
            cx,
            move || {
                let filter = match &base {
                    _ if detached => Filter::Detached(&name),
                    Some(base) => Filter::Added(&name, base),
                    None => Filter::Class(&name),
                };
                current.list(filter, OBJECTS)
            },
            move |h, objects| {
                if h.expanded == wanted {
                    h.objects = objects
                }
            },
        )
    }

    pub fn heap_reply(
        &mut self,
        req: &Value,
        result: Result<Value, Failure>,
        cx: &mut Context<Self>,
    ) {
        if req["op"] == "list" {
            match result {
                Err(e) if e.unavailable => {}
                Err(_) => self.heap.unavailable = Some(TOO_OLD.into()),
                Ok(_) => self.heap.unavailable = None,
            }
            return;
        }
        if req["capture"].as_u64() != Some(self.heap.capture)
            || !matches!(req["op"].as_str(), Some("take" | "read"))
        {
            return;
        }
        let failed = |v: &mut Self, why: &str| {
            v.heap.stage = None;
            v.errors[4] = Some(sentence(why))
        };
        let data = match result {
            Ok(data) => data,
            Err(e) => return failed(self, &e.message),
        };
        let (meta, mut received) = match self.heap.stage.take() {
            Some(Stage::Capturing) => match serde_json::from_value::<Snapshot>(data) {
                Ok(meta) => (meta, vec![]),
                Err(e) => return failed(self, &e.to_string()),
            },
            Some(Stage::Reading {
                meta,
                data: mut all,
            }) => {
                let chunk = data["data"].as_str().unwrap_or_default();
                match base64::engine::general_purpose::STANDARD.decode(chunk) {
                    Ok(chunk) if !chunk.is_empty() => all.extend(chunk),
                    _ => return failed(self, "The snapshot arrived damaged"),
                }
                (meta, all)
            }
            stage => {
                self.heap.stage = stage;
                return;
            }
        };
        if (received.len() as f64) < meta.bytes {
            received.reserve_exact((meta.bytes.min(1e9) as usize).saturating_sub(received.len()));
            self.heap_request(json!({"op":"read","snapshot":meta.id,"offset":received.len()}));
            self.heap.stage = Some(Stage::Reading {
                meta,
                data: received,
            });
            return;
        }
        self.heap_request(json!({"op":"drop","snapshot":meta.id}));
        self.heap.stage = Some(Stage::Analysing);
        let (capture, session) = (self.heap.capture, self.heap.session);
        let task = cx.background_spawn(async move { Graph::unpack(&received) });
        cx.spawn(async move |view, cx| {
            let graph = task.await;
            let _ = view.update(cx, |v, cx| {
                if v.heap.capture != capture {
                    return;
                }
                v.heap.stage = None;
                match graph {
                    Ok(graph) => v.heap_add(meta, session, Arc::new(graph), cx),
                    Err(e) => v.errors[4] = Some(e),
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn heap_add(
        &mut self,
        meta: Snapshot,
        session: u64,
        graph: Arc<Graph>,
        cx: &mut Context<Self>,
    ) {
        let h = &mut self.heap;
        if h.shots.len() == SHOTS {
            h.shots.remove(0);
        }
        h.taken += 1;
        h.shots.push(Shot {
            number: h.taken,
            meta,
            session,
            graph,
        });
        h.current = h.shots.len() - 1;
        h.base = None;
        h.open = true;
        self.heap_compute(cx)
    }

    /// The rows on screen: filtered and sorted.
    fn heap_groups(&self) -> Vec<&Group> {
        let h = &self.heap;
        let compared = h.base.is_some();
        let (sort, down) = self.heap_sort();
        let columns = if compared { COMPARED } else { ALL };
        let mut rows: Vec<&Group> = h
            .groups
            .iter()
            .filter(|g| h.engine || !g.internal)
            .filter(|g| h.filter.is_empty() || g.name.to_lowercase().contains(&h.filter))
            .filter(|g| !compared || g.change.is_some_and(|c| c.added != 0. || c.removed != 0.))
            .collect();
        rows.sort_by(|a, b| {
            let order = match sort.checked_sub(1).and_then(|i| columns.get(i)) {
                None => b.name.to_lowercase().cmp(&a.name.to_lowercase()),
                Some(c) => (c.value)(a).total_cmp(&(c.value)(b)),
            };
            if down {
                order.reverse()
            } else {
                order
            }
        });
        rows
    }
    pub fn heap_matches(&self) -> usize {
        self.heap_groups().len()
    }

    pub fn memory_tabs(&self, cx: &Context<Self>) -> Div {
        let open = self.heap.open;
        row()
            .gap_1()
            .child(self.chip("Overview", !open, Action::Heap(HeapOp::Show(false)), cx))
            .child(self.chip("Heap snapshots", open, Action::Heap(HeapOp::Show(true)), cx))
    }
    fn heap_toolbar(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let h = &self.heap;
        let mut bar = self.toolbar().child(self.memory_tabs(cx));
        if h.unavailable.is_none() {
            let sources = self
                .sources()
                .into_iter()
                .skip(1)
                .map(|s| (s.clone(), Action::Heap(HeapOp::Source(s))))
                .collect();
            bar = bar
                .child(self.divider())
                .child(self.tip(
                    self.dropdown(self.heap_source(), Action::Options(sources), cx),
                    "Whose heap: the window, a worker or an isolate",
                ))
                .child(
                    self.tip(
                        self.labeled(
                            Icon::Camera,
                            "Take heap snapshot",
                            Action::Heap(HeapOp::Take),
                            cx,
                        )
                        .when(h.stage.is_some() || self.offline.is_some(), |b| b.opacity(0.5)),
                        "Collect garbage and record every object. The source stands still meanwhile",
                    ),
                );
        }
        let status = match &h.stage {
            Some(Stage::Capturing) => Some("Capturing…".to_owned()),
            Some(Stage::Reading { meta, data }) => Some(format!(
                "Reading {:.0}%…",
                data.len() as f64 / meta.bytes.max(1.) * 100.
            )),
            Some(Stage::Analysing) => Some("Analysing…".into()),
            None if h.computing => Some("Calculating…".into()),
            None => None,
        };
        bar.when_some(status, |b, s| b.child(div().text_color(t.muted).child(s)))
            .child(div().flex_1())
            .when_some(self.heap_shot(), |b, s| {
                b.child(div().text_color(t.subtle).child(self.selectable(format!(
                    "{} objects · {} · paused {} for {}",
                    number(s.graph.objects() as f64),
                    bytes(s.graph.size() as f64),
                    s.meta.source,
                    crate::timeline::ms(s.meta.pause_ms),
                ))))
                .child(self.tip(
                    self.icon_button(
                        Icon::Trash,
                        "Delete snapshots",
                        Action::Heap(HeapOp::Delete),
                        cx,
                    ),
                    "Delete all snapshots",
                ))
            })
    }
    fn heap_choices(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let h = &self.heap;
        let label = |s: &Shot| {
            format!(
                "Snapshot {} · {} · {}",
                s.number,
                s.meta.source,
                bytes(s.graph.size() as f64)
            )
        };
        let line = || {
            row()
                .px_2()
                .py_1()
                .gap_1()
                .flex_wrap()
                .border_b_1()
                .border_color(t.border)
        };
        let mut shots = line();
        for (i, s) in h.shots.iter().enumerate() {
            shots = shots.child(self.chip(
                &label(s),
                i == h.current,
                Action::Heap(HeapOp::Current(i)),
                cx,
            ))
        }
        let Some(current) = self.heap_shot() else {
            return shots;
        };
        let mut views = line()
            .child(self.chip(
                "All objects",
                !h.detached && h.base.is_none(),
                Action::Heap(HeapOp::Detached(false)),
                cx,
            ))
            .when(current.meta.source == "main", |r| {
                r.child(self.tip(
                    self.chip(
                        &format!("Detached elements · {}", current.graph.detached()),
                        h.detached,
                        Action::Heap(HeapOp::Detached(true)),
                        cx,
                    ),
                    "Elements in no window that JavaScript still holds",
                ))
            });
        let others: Vec<_> = h
            .shots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.comparable(current))
            .collect();
        if !others.is_empty() {
            views = views
                .child(self.divider())
                .child(div().mx_1().text_color(t.muted).child("Compare with"));
            for (i, s) in others {
                views = views.child(self.chip(
                    &format!("Snapshot {}", s.number),
                    h.base == Some(i),
                    Action::Heap(HeapOp::Base((h.base != Some(i)).then_some(i))),
                    cx,
                ))
            }
        }
        if !h.detached {
            views = views.child(self.divider()).child(self.tip(
                self.chip("Engine objects", h.engine, Action::Heap(HeapOp::Engine), cx),
                "Also list what the engine makes for itself, such as code and object shapes",
            ))
        }
        column().flex_none().child(shots).child(views)
    }

    fn heap_table(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let h = &self.heap;
        let columns = if h.base.is_some() { COMPARED } else { ALL };
        let cell = |width: f32, color: Hsla, text: String| {
            div()
                .w(px(width))
                .flex_none()
                .px_1()
                .text_right()
                .font_family(t.mono)
                .text_color(color)
                .child(self.selectable(text).on_button())
        };
        let title = if h.detached { "Element" } else { "Constructor" };
        let mut head = vec![(title, 0., false)];
        head.extend(columns.iter().map(|c| (c.name, c.width, true)));
        let mut table = column().child(self.sort_head(
            &head,
            self.heap_sort(),
            |i| Action::Heap(HeapOp::Sort(i)),
            cx,
        ));
        let rows = self.heap_groups();
        for g in rows.iter().take(GROUPS) {
            let open = h.expanded.as_ref() == Some(&g.name);
            let name = match h.detached {
                true => format!("<{}>", g.name),
                false => g.name.clone(),
            };
            let expand = Action::Heap(HeapOp::Expand(g.name.clone()));
            let mut line = self
                .clickable(SharedString::from(format!("heap-{}", g.name)), expand, cx)
                .aria_label(SharedString::from(name.clone()))
                .aria_expanded(open)
                .min_h(px(24.))
                .px_2()
                .border_0()
                .rounded(px(0.))
                .border_b_1()
                .border_color(t.border.opacity(0.6))
                .hover(move |s| s.bg(t.hover))
                .child(
                    row()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .px_1()
                        .child(
                            icon(if open {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronRight
                            })
                            .size(px(12.))
                            .flex_none()
                            .text_color(t.subtle),
                        )
                        .child(
                            div()
                                .truncate()
                                .font_family(t.mono)
                                .text_color(if g.internal { t.muted } else { t.text })
                                .child(self.selectable(name).on_button()),
                        ),
                );
            for c in columns {
                let value = (c.value)(g);
                let color = match c.name {
                    "Retained size" | "Objects" | "Shallow size" => t.text,
                    _ if value == 0. => t.subtle,
                    "Deleted" => t.success,
                    "New" => t.error,
                    _ if value > 0. => t.error,
                    _ => t.success,
                };
                line = line.child(cell(c.width, color, (c.text)(value)))
            }
            table = table.child(line);
            if !open {
                continue;
            }
            for o in &h.objects.0 {
                let selected = h.selected.as_ref().is_some_and(|r| r.object.node == o.node);
                table = table.child(
                    self.clickable(
                        SharedString::from(format!("heap-object-{}", o.node)),
                        Action::Heap(HeapOp::Object(o.node)),
                        cx,
                    )
                    .aria_label(SharedString::from(format!("{} @{}", o.name, o.node)))
                    .aria_selected(selected)
                    .h(px(22.))
                    .px_2()
                    .border_0()
                    .rounded(px(0.))
                    .bg(if selected { t.selected } else { t.sunken })
                    .hover(move |s| s.bg(if selected { t.selected } else { t.hover }))
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .pl(px(28.))
                            .gap_2()
                            .font_family(t.mono)
                            .child(
                                div()
                                    .truncate()
                                    .child(self.selectable(o.name.clone()).on_button()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(t.subtle)
                                    .child(self.selectable(format!("@{}", o.node)).on_button()),
                            ),
                    )
                    .child(cell(104., t.muted, bytes(o.size)))
                    .child(cell(112., t.text, bytes(o.retained))),
                )
            }
            let more = h.objects.1.saturating_sub(h.objects.0.len());
            if more > 0 {
                table = table.child(self.note(format!(
                    "{} more, each retaining less than these",
                    number(more as f64)
                )))
            }
            if h.objects.1 == 0 && h.base.is_some() {
                table = table.child(self.note("No new objects of this constructor."))
            }
        }
        if rows.len() > GROUPS {
            table = table.child(self.note(format!(
                "{} more. Press Ctrl+F to filter by name.",
                number((rows.len() - GROUPS) as f64)
            )))
        }
        if rows.is_empty() && !h.computing {
            table = table.child(self.note(if !h.filter.is_empty() {
                "No name matches the filter."
            } else if h.detached {
                "JavaScript holds no element outside of the window."
            } else if h.base.is_some() {
                "Nothing was created or deleted between the two snapshots."
            } else {
                "The snapshot has no objects."
            }))
        }
        table
    }

    fn heap_retainers(&self, r: &Retainers, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let mut body = column().px_3().py_2().gap_2();
        if r.paths.is_empty() {
            body = body.child(self.note(if r.retainers == 0. {
                "Only the engine itself holds this object."
            } else {
                "No path from the engine's roots to this object was found."
            }))
        }
        for (i, path) in r.paths.iter().enumerate() {
            let open = self.heap.paths.contains(&i);
            let mut card = column()
                .rounded(px(6.))
                .border_1()
                .border_color(t.border)
                .overflow_hidden()
                .child(
                    self.clickable(
                        SharedString::from(format!("heap-path-{i}")),
                        Action::Heap(HeapOp::Path(i)),
                        cx,
                    )
                    .aria_expanded(open)
                    .min_h(px(26.))
                    .px_2()
                    .gap_2()
                    .border_0()
                    .rounded(px(0.))
                    .bg(t.surface)
                    .hover(move |s| s.bg(t.hover))
                    .child(
                        icon(if open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        })
                        .size(px(12.))
                        .flex_none()
                        .text_color(t.subtle),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(t.mono)
                            .child(self.selectable(expression(path)).on_button()),
                    ),
                );
            if open {
                for (at, step) in path.steps.iter().enumerate() {
                    if let Some(o) = path.omitted.filter(|o| o.after as usize == at) {
                        card = card.child(self.note(format!(
                            "{} more objects in between",
                            number(o.count as f64)
                        )))
                    }
                    let link = match step.edge.as_str() {
                        "" => "held by".to_owned(),
                        edge if edge.starts_with(['.', '[']) => format!("{edge} of"),
                        edge => format!("variable {edge} in"),
                    };
                    card = card.child(
                        self.clickable(
                            SharedString::from(format!("heap-step-{i}-{at}")),
                            Action::Heap(HeapOp::Object(step.node)),
                            cx,
                        )
                        .min_h(px(22.))
                        .pl(px(28.))
                        .pr_2()
                        .gap_2()
                        .border_0()
                        .rounded(px(0.))
                        .bg(t.sunken)
                        .hover(move |s| s.bg(t.hover))
                        .font_family(t.mono)
                        .child(
                            div()
                                .flex_none()
                                .text_color(t.accent)
                                .child(self.selectable(link).on_button()),
                        )
                        .child(
                            div()
                                .truncate()
                                .child(self.selectable(step.name.clone()).on_button()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(t.subtle)
                                .child(self.selectable(format!("@{}", step.node)).on_button()),
                        ),
                    )
                }
            }
            body = body.child(card)
        }
        let shown = r.paths.len();
        column()
            .h(relative(0.45))
            .flex_none()
            .border_t_1()
            .border_color(t.strong)
            .child(
                self.toolbar()
                    .child(
                        div().font_family(t.mono).child(
                            self.selectable(format!("{} @{}", r.object.name, r.object.node)),
                        ),
                    )
                    .child(div().text_color(t.muted).child(self.selectable(format!(
                        "retains {} · {} {} to it{}",
                        bytes(r.object.retained),
                        number(r.retainers),
                        if r.retainers == 1. {
                            "object refers"
                        } else {
                            "objects refer"
                        },
                        if (shown as f64) < r.retainers && shown == PATHS {
                            format!(", the {shown} shortest paths are shown")
                        } else {
                            String::new()
                        },
                    ))))
                    .child(div().flex_1())
                    .child(self.icon_button(
                        Icon::Close,
                        "Close retainers",
                        Action::Heap(HeapOp::CloseObject),
                        cx,
                    )),
            )
            .child(self.scroll_item("heap-retainers", &r.object.node.to_string(), body))
    }

    pub fn heap_panel(&self, cx: &Context<Self>) -> Div {
        let h = &self.heap;
        let panel = fill().child(self.heap_toolbar(cx));
        if h.shots.is_empty() {
            return panel.child(match (&h.unavailable, &h.stage) {
                (Some(why), _) => {
                    self.empty(Icon::Memory, "Heap snapshots are not available", why)
                }
                (None, Some(_)) => self.empty(
                    Icon::Camera,
                    "Taking a heap snapshot",
                    "The app continues as soon as the objects are recorded.",
                ),
                (None, None) => self.empty(
                    Icon::Camera,
                    "No heap snapshots",
                    "Take one to see which objects are alive and what holds them. Take another after using the app to compare the two.",
                ),
            });
        }
        panel
            .child(self.heap_choices(cx))
            .child(self.scroll_item(
                "heap",
                &format!("{} {:?} {}", h.current, h.base, h.detached),
                self.heap_table(cx),
            ))
            .when_some(h.selected.as_ref(), |p, r| {
                p.child(self.heap_retainers(r, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sk_devtools_proto::heap::Step;

    #[test]
    fn a_path_reads_as_an_expression() {
        let path = |steps: &[(u32, &str, &str)]| Path {
            omitted: None,
            steps: steps
                .iter()
                .map(|(node, name, edge)| Step {
                    node: *node,
                    name: (*name).into(),
                    edge: (*edge).into(),
                })
                .collect(),
        };
        for (steps, expected) in [
            (
                &[
                    (3, "Array", "[4]"),
                    (2, "Window", ".cache"),
                    (0, "<root>", ""),
                ][..],
                "Window.cache[4]",
            ),
            (
                &[(4, "Map", ""), (3, "Scope", "items"), (2, "Function", "")],
                "Function › Scope › items",
            ),
        ] {
            assert!(expression(&path(steps)).starts_with(expected));
        }
    }
}
