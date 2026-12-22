use super::*;
use gpui::{ContentMask, PathBuilder, Point, ScrollEvent, TextAlign, TextRun};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

pub const RULER: f32 = 22.;
pub const HEADER: f32 = 20.;
pub const ROW: f32 = 18.;
pub const FRAMES: f32 = 24.;
pub const MARKS: f32 = 20.;
pub const OVERVIEW: f32 = 44.;
pub const BUDGET_MS: f64 = 16.67;
/// Spans drawn at once.
const SHOWN: usize = 20_000;

#[derive(Clone)]
pub struct FrameRow {
    pub id: u64,
    pub start: f64,
    pub dur: f64,
    pub cpu: f64,
    pub marks: Vec<String>,
    pub categories: Vec<(String, f64)>,
}

#[derive(Clone)]
pub struct SpanRow {
    pub id: u64,
    pub parent: Option<u64>,
    pub frame: u64,
    pub category: String,
    pub name: String,
    pub start: f64,
    pub dur: f64,
    pub self_ms: f64,
    pub depth: usize,
    pub gpu: Option<usize>,
    pub site: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Span(usize),
    Frame(usize),
    Mark(usize),
}

#[derive(Clone, Copy)]
enum Drag {
    Select { from: f64, x: f32 },
    Pan { x: f32, view: (f64, f64) },
    Overview { from: f64, x: f32 },
}

#[derive(Clone, Copy, Default)]
pub struct Lanes {
    pub frames: f32,
    pub marks: Option<f32>,
    pub main: f32,
    pub main_rows: usize,
    pub gpu: Option<f32>,
    pub gpu_rows: usize,
    pub height: f32,
}

pub struct Timeline {
    pub live: bool,
    /// Every span of an opened file; a live recording loads the visible ones from the app.
    pub all: Option<Rc<Vec<SpanRow>>>,
    pub session: f64,
    pub frames: Rc<Vec<FrameRow>>,
    pub spans: Rc<Vec<SpanRow>>,
    pub loaded: Option<(f64, f64, f64)>,
    pub loading: bool,
    pub truncated: bool,
    pub view: Option<(f64, f64)>,
    pub range: Option<(f64, f64)>,
    pub hover: Option<Hit>,
    pub selected: Option<Hit>,
    pub tab: usize,
    pub sort: (usize, bool),
    /// The rows of the call tree that are not in their first state.
    pub open: HashSet<u64>,
    pub area: Rc<Cell<Bounds<Pixels>>>,
    pub overview: Rc<Cell<Bounds<Pixels>>>,
    pub chart: Rc<Cell<Bounds<Pixels>>>,
    pub chart_x: Option<f32>,
    pub lanes: Cell<Lanes>,
    pub scales: RefCell<HashMap<&'static str, f64>>,
    drag: Option<Drag>,
}
impl Default for Timeline {
    fn default() -> Self {
        Self {
            live: true,
            all: None,
            session: 0.,
            frames: Rc::default(),
            spans: Rc::default(),
            loaded: None,
            loading: false,
            truncated: false,
            view: None,
            range: None,
            hover: None,
            selected: None,
            tab: 0,
            sort: (0, true),
            open: HashSet::new(),
            area: Rc::default(),
            overview: Rc::default(),
            chart: Rc::default(),
            chart_x: None,
            lanes: Cell::default(),
            scales: RefCell::default(),
            drag: None,
        }
    }
}

pub fn category_color(t: &Theme, category: &str) -> Hsla {
    let pick = |light: u32, dark: u32| Hsla::from(rgb(if t.dark { dark } else { light }));
    match category {
        "js" => pick(0xf1c453, 0xd8b04a),
        "microtask" => pick(0xf3d27c, 0xc9a85a),
        "style" => pick(0xb995f0, 0x9d7fd6),
        "layout" => pick(0x9c79dc, 0x8a6cc6),
        "render" => pick(0x74c69d, 0x5fae86),
        "paint" => pick(0x5cb98a, 0x4f9e77),
        "native" => pick(0x9db4d6, 0x7189ad),
        "wait" => pick(0xc3c7ce, 0x5d636d),
        "user" => pick(0x7fb0ff, 0x5f8fe0),
        "host" => pick(0xef9f6b, 0xc98557),
        _ => pick(0xb6bcc6, 0x6b727d),
    }
}
pub fn budget_color(t: &Theme, busy: f64) -> Hsla {
    if busy > BUDGET_MS * 2. {
        t.error
    } else if busy > BUDGET_MS {
        t.warn
    } else {
        t.success
    }
}
pub fn category_label(category: &str) -> &str {
    match category {
        "js" => "Scripting",
        "microtask" => "Microtasks",
        "style" => "Style",
        "layout" => "Layout",
        "render" => "Rendering",
        "paint" => "Painting",
        "native" => "Native",
        "wait" => "GPU wait",
        "user" => "Markers",
        "host" => "Host calls",
        other => other,
    }
}

pub fn nice(n: f64) -> f64 {
    if n <= 0. || !n.is_finite() {
        return 1.;
    }
    let base = 10f64.powf(n.log10().floor());
    let step = [1., 2., 2.5, 5., 10.]
        .into_iter()
        .find(|s| s * base >= n)
        .unwrap_or(10.);
    step * base
}
fn tick(span: f64, px_width: f32) -> f64 {
    let target = span / (px_width as f64 / 110.).max(1.);
    let base = 10f64.powf(target.log10().floor());
    [1., 2., 5., 10.]
        .into_iter()
        .map(|s| s * base)
        .find(|s| *s >= target)
        .unwrap_or(10. * base)
}
pub fn ms(v: f64) -> String {
    if v >= 1000. {
        format!("{:.2} s", v / 1000.)
    } else if v >= 100. {
        format!("{v:.0} ms")
    } else if v >= 10. {
        format!("{v:.1} ms")
    } else if v >= 0.01 || v == 0. {
        format!("{v:.2} ms")
    } else {
        format!("{:.0} µs", v * 1000.)
    }
}
fn ruler_label(v: f64, step: f64) -> String {
    if step >= 1000. {
        format!("{:.0} s", v / 1000.)
    } else if step >= 1. {
        format!("{v:.0} ms")
    } else if step >= 0.1 {
        format!("{v:.1} ms")
    } else {
        format!("{v:.2} ms")
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint_text(
    w: &mut Window,
    cx: &mut App,
    text: &str,
    origin: Point<Pixels>,
    color: Hsla,
    size: f32,
    family: &'static str,
    max: Option<f32>,
) -> f32 {
    let mut text = text.to_owned();
    if let Some(max) = max {
        let room = (max / (size * 0.56)).floor() as usize;
        if room < 2 {
            return 0.;
        }
        if text.chars().count() > room {
            text = text.chars().take(room - 1).collect::<String>() + "…";
        }
    }
    let run = TextRun {
        len: text.len(),
        font: font(family),
        color,
        ..Default::default()
    };
    let line = w
        .text_system()
        .shape_line(SharedString::from(text), px(size), &[run], None);
    let width = f32::from(line.width);
    let _ = line.paint(origin, px(size + 4.), TextAlign::Left, None, w, cx);
    width
}

fn mask(bounds: Bounds<Pixels>) -> Option<ContentMask<Pixels>> {
    Some(ContentMask {
        bounds,
        ..Default::default()
    })
}

pub fn frame_rows(page: &Value) -> Vec<FrameRow> {
    array(&page["frames"])
        .iter()
        .map(|f| FrameRow {
            id: count(&f["id"]),
            start: f["startMs"].as_f64().unwrap_or_default(),
            dur: f["durationMs"].as_f64().unwrap_or_default(),
            cpu: f["cpuMs"].as_f64().unwrap_or_default(),
            marks: array(&f["marks"]).iter().map(text).collect(),
            categories: array(&f["categories"])
                .iter()
                .map(|c| {
                    (
                        text(&c["category"]),
                        c["selfMs"].as_f64().unwrap_or_default(),
                    )
                })
                .collect(),
        })
        .collect()
}
pub fn span_rows(data: &Value) -> Vec<SpanRow> {
    let mut rows: Vec<SpanRow> = array(&data["spans"])
        .iter()
        .map(|s| {
            let site = &s["callsite"];
            SpanRow {
                id: count(&s["id"]),
                parent: s["parentId"].as_f64().map(|n| n as u64),
                frame: count(&s["frameId"]),
                category: text(&s["category"]),
                name: text(&s["name"]),
                start: s["startMs"].as_f64().unwrap_or_default(),
                dur: s["durationMs"].as_f64().unwrap_or_default(),
                self_ms: s["selfMs"].as_f64().unwrap_or_default(),
                depth: count(&s["depth"]) as usize,
                gpu: None,
                site: site["url"].as_str().filter(|u| !u.is_empty()).map(|url| {
                    let file = url.rsplit(['/', '\\']).next().unwrap_or(url);
                    match site["line"].as_u64() {
                        Some(line) => format!("{file}:{line}"),
                        None => file.to_owned(),
                    }
                }),
            }
        })
        .collect();
    let is_gpu = |s: &SpanRow| s.category == "wait" || s.name.starts_with("D3D12");
    let index: HashMap<u64, usize> = rows.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by_key(|&i| rows[i].depth);
    let mut nested = vec![0; rows.len()];
    for i in order {
        let parent = rows[i].parent.and_then(|p| index.get(&p));
        nested[i] = parent.map_or(0, |&p| nested[p]);
        if is_gpu(&rows[i]) {
            rows[i].gpu = Some(nested[i]);
            nested[i] += 1;
        }
    }
    rows
}

impl Timeline {
    pub fn file(frames: Vec<FrameRow>, spans: Vec<SpanRow>) -> Self {
        Self {
            live: false,
            all: Some(Rc::new(spans)),
            frames: Rc::new(frames),
            ..Self::default()
        }
    }
    pub fn reset(&mut self) {
        let live = self.live;
        let tab = self.tab;
        *self = Self {
            live,
            tab,
            ..Self::default()
        };
    }
    pub fn total(&self) -> (f64, f64) {
        let first = self.frames.first().map_or(0., |f| f.start);
        let last = self
            .frames
            .iter()
            .map(|f| f.start + f.dur)
            .fold(first + 1., f64::max);
        (first, last)
    }
    pub fn visible(&self) -> (f64, f64) {
        self.view.unwrap_or_else(|| self.total())
    }
    pub fn merge(&mut self, page: &Value) {
        let session = page["sessionId"].as_f64().unwrap_or_default();
        if session != self.session {
            self.reset();
            self.session = session;
        }
        let rows = frame_rows(page);
        let frames = Rc::make_mut(&mut self.frames);
        if rows
            .first()
            .is_some_and(|r| frames.first().is_some_and(|f| r.id < f.id))
        {
            frames.clear();
        }
        let last = frames.last().map(|f| f.id);
        frames.extend(rows.into_iter().filter(|r| last.is_none_or(|l| r.id > l)));
    }
    pub fn ingest_spans(&mut self, data: &Value) {
        let at = |key: &str| data[key].as_f64().unwrap_or_default();
        self.show(
            span_rows(data),
            data["truncated"] == true,
            (at("fromMs"), at("toMs"), at("minMs")),
        );
    }
    /// Shows the spans of an opened file that the view has room for.
    pub fn load_file(&mut self) {
        if let Some(all) = self.all.clone()
            && let Some((a, b, min)) = self.wanted()
        {
            let visible = |s: &&SpanRow| s.dur >= min && s.start + s.dur >= a && s.start <= b;
            let mut rows: Vec<SpanRow> = all
                .iter()
                .filter(visible)
                .take(SHOWN + 1)
                .cloned()
                .collect();
            let truncated = rows.len() > SHOWN;
            rows.truncate(SHOWN);
            self.show(rows, truncated, (a, b, min));
        }
    }
    fn show(&mut self, rows: Vec<SpanRow>, truncated: bool, loaded: (f64, f64, f64)) {
        self.spans = Rc::new(rows);
        self.truncated = truncated;
        self.loaded = Some(loaded);
        self.loading = false;
        if matches!(self.hover, Some(Hit::Span(_))) {
            self.hover = None
        }
        if matches!(self.selected, Some(Hit::Span(_))) {
            self.selected = None
        }
    }
    pub fn wanted(&self) -> Option<(f64, f64, f64)> {
        if self.frames.is_empty() || self.loading || self.drag.is_some() {
            return None;
        }
        let (a, b) = self.visible();
        let width = f32::from(self.area.get().size.width).max(400.) as f64;
        let min = (b - a) / width * 0.75;
        match self.loaded {
            Some((la, lb, lm)) if la <= a && lb >= b && lm <= min * 2.5 => None,
            _ => {
                let pad = (b - a) * 0.25;
                Some(((a - pad).max(0.), b + pad, min))
            }
        }
    }
    pub fn layout(&self) -> Lanes {
        let mut y = RULER + HEADER;
        let frames = y;
        y += FRAMES;
        let marks = self.frames.iter().any(|f| !f.marks.is_empty()).then(|| {
            let at = y + HEADER;
            y = at + MARKS;
            at
        });
        let main_rows = self
            .spans
            .iter()
            .map(|s| s.depth + 1)
            .max()
            .unwrap_or(1)
            .max(1);
        let main = y + HEADER;
        y = main + main_rows as f32 * ROW;
        let gpu_rows = self
            .spans
            .iter()
            .filter_map(|s| s.gpu.map(|d| d + 1))
            .max()
            .unwrap_or(0);
        let gpu = (gpu_rows > 0).then(|| {
            let at = y + HEADER;
            y = at + gpu_rows as f32 * ROW;
            at
        });
        Lanes {
            frames,
            marks,
            main,
            main_rows,
            gpu,
            gpu_rows,
            height: y + 8.,
        }
    }
    fn at(&self, x: f32) -> f64 {
        let b = self.area.get();
        let (a, z) = self.visible();
        a + ((x - f32::from(b.left())) / f32::from(b.size.width).max(1.)) as f64 * (z - a)
    }
    fn overview_at(&self, x: f32) -> f64 {
        let b = self.overview.get();
        let (a, z) = self.total();
        a + ((x - f32::from(b.left())) / f32::from(b.size.width).max(1.)).clamp(0., 1.) as f64
            * (z - a)
    }
    pub fn set_view(&mut self, from: f64, to: f64) {
        let (a, z) = self.total();
        let span = (to - from).clamp(0.05, (z - a).max(0.05));
        let from = from.clamp(a, (z - span).max(a));
        self.view = if span >= z - a - 1e-6 {
            None
        } else {
            Some((from, from + span))
        };
    }
    pub fn zoom(&mut self, factor: f64, center: Option<f64>) {
        let (a, z) = self.visible();
        let c = center.unwrap_or((a + z) / 2.);
        self.set_view(c - (c - a) * factor, c + (z - c) * factor);
    }
    pub fn wheel(&mut self, e: &ScrollEvent) -> bool {
        let d = e.delta.pixel_delta(px(20.));
        let (a, z) = self.visible();
        if e.modifiers.control || e.modifiers.platform {
            let factor = (1.0015f64).powf(f64::from(f32::from(d.y)));
            self.zoom(
                factor.clamp(0.5, 2.),
                Some(self.at(f32::from(e.position.x))),
            );
            true
        } else if e.modifiers.shift || f32::from(d.x).abs() > f32::from(d.y).abs() {
            let delta = if f32::from(d.x).abs() > 0. { d.x } else { d.y };
            let shift = -(f32::from(delta) / f32::from(self.area.get().size.width).max(1.)) as f64
                * (z - a);
            self.set_view(a + shift, z + shift);
            true
        } else {
            false
        }
    }
    pub fn press(&mut self, x: f32, pan: bool) {
        self.drag = Some(if pan {
            Drag::Pan {
                x,
                view: self.visible(),
            }
        } else {
            Drag::Select {
                from: self.at(x),
                x,
            }
        });
    }
    pub fn press_overview(&mut self, x: f32) {
        self.drag = Some(Drag::Overview {
            from: self.overview_at(x),
            x,
        });
    }
    pub fn dragging(&mut self, x: f32) -> bool {
        match self.drag {
            Some(Drag::Select { from, x: start }) if (x - start).abs() > 3. => {
                let to = self.at(x);
                self.range = Some((from.min(to), from.max(to)));
                true
            }
            Some(Drag::Pan { x: start, view }) => {
                let width = f32::from(self.area.get().size.width).max(1.);
                let shift = -((x - start) / width) as f64 * (view.1 - view.0);
                self.set_view(view.0 + shift, view.1 + shift);
                true
            }
            Some(Drag::Overview { from, x: start }) if (x - start).abs() > 3. => {
                let to = self.overview_at(x);
                self.set_view(from.min(to), from.max(to));
                true
            }
            _ => false,
        }
    }
    pub fn release(&mut self, x: f32) -> bool {
        match self.drag.take() {
            Some(Drag::Overview { from, x: start }) => {
                if (x - start).abs() <= 3. {
                    let (a, z) = self.visible();
                    let half = (z - a) / 2.;
                    if self.view.is_some() {
                        self.set_view(from - half, from + half);
                    }
                }
                true
            }
            Some(_) => true,
            None => false,
        }
    }
    pub fn click(&mut self, moved: bool) {
        if moved {
            return;
        }
        self.range = None;
        self.selected = self.hover;
        if let Some(Hit::Frame(i)) = self.hover
            && let Some(f) = self.frames.get(i)
        {
            let pad = f.dur * 0.15;
            self.set_view(f.start - pad, f.start + f.dur + pad);
        }
    }
    pub fn moved(&self, x: f32) -> bool {
        match self.drag {
            Some(Drag::Select { x: start, .. }) => (x - start).abs() > 3.,
            _ => true,
        }
    }
    pub fn hit(&self, pos: Point<Pixels>) -> Option<Hit> {
        let b = self.area.get();
        if !b.contains(&pos) {
            return None;
        }
        let lanes = self.lanes.get();
        let y = f32::from(pos.y - b.top());
        let t = self.at(f32::from(pos.x));
        let (a, z) = self.visible();
        let slack = (z - a) / f32::from(b.size.width).max(1.) as f64 * 2.;
        if y >= lanes.frames && y < lanes.frames + FRAMES {
            return self
                .frames
                .iter()
                .position(|f| t >= f.start && t <= f.start + f.dur)
                .map(Hit::Frame);
        }
        if let Some(m) = lanes.marks
            && y >= m
            && y < m + MARKS
        {
            return self
                .frames
                .iter()
                .position(|f| !f.marks.is_empty() && (t - f.start).abs() <= slack * 4.)
                .map(Hit::Mark);
        }
        let row = |top: f32, rows: usize| -> Option<usize> {
            (y >= top && y < top + rows as f32 * ROW).then(|| ((y - top) / ROW) as usize)
        };
        if let Some(depth) = row(lanes.main, lanes.main_rows) {
            return self
                .spans
                .iter()
                .position(|s| {
                    s.depth == depth && t >= s.start - slack && t <= s.start + s.dur + slack
                })
                .map(Hit::Span);
        }
        if let Some(g) = lanes.gpu
            && let Some(depth) = row(g, lanes.gpu_rows)
        {
            return self
                .spans
                .iter()
                .position(|s| {
                    s.gpu == Some(depth) && t >= s.start - slack && t <= s.start + s.dur + slack
                })
                .map(Hit::Span);
        }
        None
    }
    pub fn range_or_view(&self) -> (f64, f64) {
        self.range.unwrap_or_else(|| self.visible())
    }
}

impl Inspector {
    pub fn sync_timeline(&mut self) {
        if self.panel != 3 || self.timeline.live {
            return;
        }
        if self.timeline.all.is_some() {
            return self.timeline.load_file();
        }
        if self.tools.get("trace")["recording"] == true {
            return;
        }
        if let Some((a, b, min)) = self.timeline.wanted() {
            self.timeline.loading = true;
            self.send_tool(
                json!({"cmd":"trace","op":"spans","fromMs":a,"toMs":b,"minMs":min,"limit":SHOWN}),
            );
        }
    }
    pub fn timeline_tip(&self) -> Option<Div> {
        let tl = &self.timeline;
        let t = self.theme;
        let hit = tl.hover?;
        if self.panel != 3 || tl.live {
            return None;
        }
        let mut lines: Vec<(String, Hsla)> = vec![];
        let title;
        let mut swatch = None;
        match hit {
            Hit::Span(i) => {
                let s = tl.spans.get(i)?;
                title = s.name.clone();
                swatch = Some(category_color(&t, &s.category));
                lines.push((
                    format!("{} total · {} self", ms(s.dur), ms(s.self_ms)),
                    t.text,
                ));
                lines.push((
                    format!("{} · frame {}", category_label(&s.category), s.frame),
                    t.muted,
                ));
                if let Some(site) = &s.site {
                    lines.push((site.clone(), t.accent));
                }
            }
            Hit::Frame(i) => {
                let f = tl.frames.get(i)?;
                title = format!("Frame {}", f.id);
                lines.push((
                    format!("{} busy · {} until the next frame", ms(f.cpu), ms(f.dur)),
                    t.text,
                ));
                lines.push((
                    if f.cpu > BUDGET_MS {
                        format!("{} over the 16.7 ms budget", ms(f.cpu - BUDGET_MS))
                    } else {
                        "Within the 16.7 ms budget".into()
                    },
                    if f.cpu > BUDGET_MS { t.warn } else { t.muted },
                ));
            }
            Hit::Mark(i) => {
                let f = tl.frames.get(i)?;
                title = f.marks.join(", ");
                lines.push((format!("Marker at {}", ms(f.start - tl.total().0)), t.muted));
            }
        }
        let (x, y) = self.mouse;
        Some(
            column()
                .absolute()
                .left(px(x + 14.))
                .top(px(y + 18.))
                .max_w(px(360.))
                .occlude()
                .px_2()
                .py(px(6.))
                .gap(px(2.))
                .rounded(px(4.))
                .bg(t.raised)
                .border_1()
                .border_color(t.border)
                .shadow_lg()
                .text_size(px(12.))
                .child(
                    row()
                        .gap_2()
                        .when_some(swatch, |r, c| {
                            r.child(div().size(px(8.)).rounded(px(2.)).bg(c))
                        })
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .truncate()
                                .child(title),
                        ),
                )
                .children(
                    lines
                        .into_iter()
                        .map(|(s, c)| div().text_color(c).truncate().child(s)),
                ),
        )
    }
    pub fn tracks(&self, cx: &Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let tl = &self.timeline;
        let lanes = tl.layout();
        tl.lanes.set(lanes);
        let frames = tl.frames.clone();
        let spans = tl.spans.clone();
        let (a, z) = tl.visible();
        let origin = tl.total().0;
        let range = tl.range;
        let hover = tl.hover;
        let selected = tl.selected;
        let area = tl.area.clone();
        let ui = t.ui;
        let canvas = gpui::canvas(
            move |bounds, _, _| area.set(bounds),
            move |bounds, _, w, cx| {
                let width = f32::from(bounds.size.width);
                let left = f32::from(bounds.left());
                let top = f32::from(bounds.top());
                let span = (z - a).max(1e-6);
                let x_of = |v: f64| left + ((v - a) / span) as f32 * width;
                w.with_content_mask(mask(bounds), |w| {
                    let step = tick(span, width);
                    let mut v = (a / step).ceil() * step;
                    while v <= z {
                        let x = x_of(v).round();
                        w.paint_quad(gpui::fill(
                            Bounds::new(point(px(x), px(top)), size(px(1.), bounds.size.height)),
                            t.border.opacity(0.7),
                        ));
                        paint_text(
                            w,
                            cx,
                            &ruler_label(v - origin, step),
                            point(px(x + 4.), px(top + 4.)),
                            t.subtle,
                            10.,
                            ui,
                            None,
                        );
                        v += step;
                    }
                    w.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(left), px(top + RULER - 1.)),
                            size(bounds.size.width, px(1.)),
                        ),
                        t.border,
                    ));
                    let mut header = |y: f32, label: &str| {
                        w.paint_quad(gpui::fill(
                            Bounds::new(
                                point(px(left), px(top + y - HEADER)),
                                size(bounds.size.width, px(HEADER)),
                            ),
                            t.bar.opacity(0.92),
                        ));
                        paint_text(
                            w,
                            cx,
                            label,
                            point(px(left + 8.), px(top + y - HEADER + 3.)),
                            t.muted,
                            11.,
                            ui,
                            None,
                        );
                    };
                    header(lanes.frames, "Frames");
                    if let Some(m) = lanes.marks {
                        header(m, "Markers");
                    }
                    header(lanes.main, "Main thread");
                    if let Some(g) = lanes.gpu {
                        header(g, "GPU · submit and present");
                    }
                    for (i, f) in frames.iter().enumerate() {
                        if f.start + f.dur < a || f.start > z {
                            continue;
                        }
                        let x0 = x_of(f.start);
                        let x1 = x_of(f.start + f.dur).max(x0 + 1.);
                        let color = budget_color(&t, f.cpu);
                        let lit = hover == Some(Hit::Frame(i)) || selected == Some(Hit::Frame(i));
                        let slot = Bounds::new(
                            point(px(x0 + 0.5), px(top + lanes.frames + 3.)),
                            size(px((x1 - x0 - 1.).max(1.)), px(FRAMES - 6.)),
                        );
                        w.paint_quad(
                            gpui::fill(slot, t.hover)
                                .corner_radii(2.)
                                .border_widths(1.)
                                .border_color(if lit { t.focus } else { t.border }),
                        );
                        let busy = (x_of(f.start + f.cpu) - x0).clamp(1., (x1 - x0 - 1.).max(1.));
                        w.paint_quad(
                            gpui::fill(
                                Bounds::new(slot.origin, size(px(busy), slot.size.height)),
                                color.opacity(if lit { 0.85 } else { 0.6 }),
                            )
                            .corner_radii(2.),
                        );
                        if x1 - x0 > 44. {
                            paint_text(
                                w,
                                cx,
                                &ms(f.cpu),
                                point(px(x0 + 5.), px(top + lanes.frames + 6.)),
                                t.text,
                                10.,
                                ui,
                                Some(x1 - x0 - 8.),
                            );
                        }
                        if let Some(m) = lanes.marks
                            && !f.marks.is_empty()
                        {
                            let x = x0;
                            let mid = top + m + MARKS / 2.;
                            let mut diamond = PathBuilder::fill();
                            diamond.move_to(point(px(x), px(mid - 5.)));
                            diamond.line_to(point(px(x + 5.), px(mid)));
                            diamond.line_to(point(px(x), px(mid + 5.)));
                            diamond.line_to(point(px(x - 5.), px(mid)));
                            diamond.close();
                            if let Ok(path) = diamond.build() {
                                w.paint_path(path, t.warn);
                            }
                            w.paint_quad(gpui::fill(
                                Bounds::new(
                                    point(px(x), px(top + lanes.frames)),
                                    size(px(1.), px(lanes.height - lanes.frames)),
                                ),
                                t.warn.opacity(0.35),
                            ));
                            paint_text(
                                w,
                                cx,
                                &f.marks.join(", "),
                                point(px(x + 8.), px(mid - 7.)),
                                t.text,
                                11.,
                                ui,
                                Some(180.),
                            );
                        }
                    }
                    let mut block = |s: &SpanRow, y: f32, i: usize| {
                        if s.start + s.dur < a || s.start > z {
                            return;
                        }
                        let x0 = x_of(s.start).max(left - 2.);
                        let x1 = x_of(s.start + s.dur).min(left + width + 2.);
                        let w_px = (x1 - x0).max(1.);
                        let color = category_color(&t, &s.category);
                        let lit = hover == Some(Hit::Span(i));
                        let chosen = selected == Some(Hit::Span(i));
                        let b = Bounds::new(
                            point(px(x0), px(y + 1.)),
                            size(px((w_px - 0.5).max(1.)), px(ROW - 2.)),
                        );
                        w.paint_quad(
                            gpui::fill(b, if lit { color.opacity(0.78) } else { color })
                                .corner_radii(1.5),
                        );
                        if chosen {
                            w.paint_quad(
                                gpui::outline(b, t.focus, gpui::BorderStyle::Solid)
                                    .corner_radii(1.5),
                            );
                        }
                        if w_px > 24. {
                            paint_text(
                                w,
                                cx,
                                &s.name,
                                point(px(x0.max(left) + 4.), px(y + 2.)),
                                Hsla::from(rgb(0x1b1d21)),
                                11.,
                                ui,
                                Some(w_px - 8.),
                            );
                        }
                    };
                    for (i, s) in spans.iter().enumerate() {
                        block(s, top + lanes.main + s.depth as f32 * ROW, i);
                    }
                    if let Some(g) = lanes.gpu {
                        for (i, s) in spans.iter().enumerate() {
                            if let Some(d) = s.gpu {
                                block(s, top + g + d as f32 * ROW, i);
                            }
                        }
                    }
                    if let Some((r0, r1)) = range {
                        let x0 = x_of(r0);
                        let x1 = x_of(r1);
                        w.paint_quad(gpui::fill(
                            Bounds::new(
                                point(px(x0), px(top)),
                                size(px((x1 - x0).max(1.)), bounds.size.height),
                            ),
                            t.accent.opacity(0.12),
                        ));
                        for x in [x0, x1] {
                            w.paint_quad(gpui::fill(
                                Bounds::new(
                                    point(px(x), px(top)),
                                    size(px(1.), bounds.size.height),
                                ),
                                t.accent.opacity(0.8),
                            ));
                        }
                    }
                });
            },
        )
        .w_full()
        .h(px(lanes.height));
        div()
            .id("tracks")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scrolls.get("tracks"))
            .cursor(CursorStyle::Arrow)
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                let hit = v.timeline.hit(e.position);
                if hit != v.timeline.hover {
                    v.timeline.hover = hit;
                    cx.notify()
                } else if hit.is_some() {
                    cx.notify()
                }
            }))
            .on_hover(cx.listener(|v, over: &bool, _, cx| {
                if !*over && v.timeline.hover.is_some() {
                    v.timeline.hover = None;
                    cx.notify()
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    v.timeline.press(f32::from(e.position.x), e.modifiers.shift);
                    cx.notify()
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|v, e: &MouseDownEvent, _, _| {
                    v.timeline.press(f32::from(e.position.x), true)
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, e: &gpui::MouseUpEvent, _, cx| {
                    let x = f32::from(e.position.x);
                    let moved = v.timeline.moved(x);
                    v.timeline.click(moved);
                    cx.notify()
                }),
            )
            .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
                if v.timeline.wheel(e) {
                    cx.stop_propagation();
                    cx.notify()
                }
            }))
            .child(canvas)
    }
    pub fn overview(&self, cx: &Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let tl = &self.timeline;
        let frames = tl.frames.clone();
        let (a, z) = tl.total();
        let view = tl.view;
        let cell = tl.overview.clone();
        // Scaled to the busiest frame, so an app far under budget still shows its shape.
        let peak = frames
            .iter()
            .map(|f| f.cpu)
            .fold(1., f64::max)
            .min(BUDGET_MS * 4.)
            * 1.1;
        let canvas = gpui::canvas(
            move |bounds, _, _| cell.set(bounds),
            move |bounds, _, w, _| {
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height) - 4.;
                let left = f32::from(bounds.left());
                let bottom = f32::from(bounds.bottom());
                let span = (z - a).max(1e-6);
                let x_of = |v: f64| left + ((v - a) / span) as f32 * width;
                let h_of = |v: f64| (v.min(peak) / peak) as f32 * height;
                w.with_content_mask(mask(bounds), |w| {
                    w.paint_quad(gpui::fill(
                        Bounds::new(point(px(left), px(bottom - 1.)), size(px(width), px(1.))),
                        t.border,
                    ));
                    for f in frames.iter() {
                        let x0 = x_of(f.start);
                        let x1 = x_of(f.start + f.dur).max(x0 + 1.);
                        let bar = (x1 - x0 - 0.5).max(1.);
                        let mut y = bottom;
                        let mut drawn = 0.;
                        for (category, self_ms) in &f.categories {
                            let h = h_of(*self_ms);
                            if h < 0.25 {
                                continue;
                            }
                            y -= h;
                            drawn += self_ms;
                            w.paint_quad(gpui::fill(
                                Bounds::new(point(px(x0), px(y)), size(px(bar), px(h))),
                                category_color(&t, category).opacity(0.85),
                            ));
                        }
                        let rest =
                            h_of((f.cpu - drawn).max(0.)).max(if drawn > 0. { 0. } else { 1. });
                        w.paint_quad(gpui::fill(
                            Bounds::new(point(px(x0), px(y - rest)), size(px(bar), px(rest))),
                            if drawn > 0. {
                                t.subtle.opacity(0.5)
                            } else {
                                budget_color(&t, f.cpu).opacity(0.6)
                            },
                        ));
                    }
                    if BUDGET_MS < peak {
                        let budget = bottom - h_of(BUDGET_MS);
                        let mut dash = PathBuilder::stroke(px(1.)).dash_array(&[px(3.), px(3.)]);
                        dash.move_to(point(px(left), px(budget)));
                        dash.line_to(point(px(left + width), px(budget)));
                        if let Ok(path) = dash.build() {
                            w.paint_path(path, t.warn.opacity(0.7));
                        }
                    }
                    if let Some((v0, v1)) = view {
                        let x0 = x_of(v0);
                        let x1 = x_of(v1);
                        let shade = t.surface.opacity(0.65);
                        w.paint_quad(gpui::fill(
                            Bounds::new(
                                point(px(left), bounds.top()),
                                size(px(x0 - left), bounds.size.height),
                            ),
                            shade,
                        ));
                        w.paint_quad(gpui::fill(
                            Bounds::new(
                                point(px(x1), bounds.top()),
                                size(px(left + width - x1), bounds.size.height),
                            ),
                            shade,
                        ));
                        w.paint_quad(
                            gpui::outline(
                                Bounds::new(
                                    point(px(x0), bounds.top()),
                                    size(px((x1 - x0).max(2.)), bounds.size.height),
                                ),
                                t.accent,
                                gpui::BorderStyle::Solid,
                            )
                            .corner_radii(2.),
                        );
                    }
                });
            },
        )
        .size_full();
        div()
            .id("overview")
            .h(px(OVERVIEW))
            .flex_none()
            .mx_2()
            .my_1()
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    v.timeline.press_overview(f32::from(e.position.x));
                    cx.notify()
                }),
            )
            .child(canvas)
    }
}
