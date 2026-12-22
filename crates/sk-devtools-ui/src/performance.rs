use super::*;
use crate::timeline::{
    category_color, category_label, ms, nice, paint_text, Hit, SpanRow, BUDGET_MS,
};
use gpui::PathBuilder;
use sk_devtools_client::series;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

pub const LIVE: usize = 120;
const TABS: &[&str] = &["Summary", "Bottom-up", "Call tree"];

#[derive(Clone, Debug)]
pub enum PerfOp {
    Live(bool),
    ZoomIn,
    ZoomOut,
    Fit,
    Tab(usize),
    Sort(usize),
    Open(u64),
    ClearRange,
}

struct Metric {
    key: &'static str,
    label: &'static str,
    unit: &'static str,
    color: Hsla,
    floor: f64,
}

/// The calls of one name under one parent row.
struct Node<'a> {
    name: &'a str,
    category: &'a str,
    /// Stays the same when the tree is built again from other spans.
    key: u64,
    total: f64,
    self_ms: f64,
    count: usize,
    children: Vec<usize>,
}

/// The rows of the call tree and which of them are at its top.
fn call_nodes<'a>(spans: impl Iterator<Item = &'a SpanRow>) -> (Vec<Node<'a>>, Vec<usize>) {
    let mut spans: Vec<_> = spans.collect();
    spans.sort_by_key(|s| s.depth);
    let mut nodes: Vec<Node> = vec![];
    let mut roots = vec![];
    let mut found: HashMap<(Option<usize>, &str), usize> = HashMap::new();
    let mut of_span: HashMap<u64, usize> = HashMap::with_capacity(spans.len());
    for s in spans {
        let parent = s.parent.and_then(|p| of_span.get(&p)).copied();
        let at = *found.entry((parent, &s.name)).or_insert_with(|| {
            let mut key = DefaultHasher::new();
            (parent.map(|p| nodes[p].key), &s.name).hash(&mut key);
            nodes.push(Node {
                name: &s.name,
                category: &s.category,
                key: key.finish(),
                total: 0.,
                self_ms: 0.,
                count: 0,
                children: vec![],
            });
            let at = nodes.len() - 1;
            match parent {
                Some(p) => nodes[p].children.push(at),
                None => roots.push(at),
            }
            at
        });
        of_span.insert(s.id, at);
        nodes[at].total += s.dur;
        nodes[at].self_ms += s.self_ms;
        nodes[at].count += 1;
    }
    (nodes, roots)
}

impl Inspector {
    pub fn perf_op(&mut self, op: PerfOp) {
        let tl = &mut self.timeline;
        match op {
            PerfOp::Live(live) => tl.live = live,
            PerfOp::ZoomIn => tl.zoom(0.5, None),
            PerfOp::ZoomOut => tl.zoom(2., None),
            PerfOp::Fit => {
                tl.view = None;
                tl.range = None
            }
            PerfOp::Tab(i) => tl.tab = i,
            PerfOp::Sort(i) => {
                tl.sort = if tl.sort.0 == i {
                    (i, !tl.sort.1)
                } else {
                    (i, true)
                }
            }
            PerfOp::Open(key) => {
                if !tl.open.remove(&key) {
                    tl.open.insert(key);
                }
            }
            PerfOp::ClearRange => tl.range = None,
        }
    }
    fn scale(&self, key: &'static str, peak: f64, floor: f64) -> f64 {
        let want = nice((peak * 1.15).max(floor));
        let mut scales = self.timeline.scales.borrow_mut();
        let current = scales.entry(key).or_insert(want);
        if want > *current || want < *current / 2.5 {
            *current = want;
        }
        *current
    }
    fn chart(
        &self,
        m: &Metric,
        points: Vec<(f32, f64)>,
        budget: Option<f64>,
        scale: f64,
    ) -> gpui::Canvas<()> {
        let t = self.theme;
        let color = m.color;
        let hover = self.timeline.chart_x;
        let cell = self.timeline.chart.clone();
        let unit = m.unit;
        let ui = t.ui;
        gpui::canvas(
            move |bounds, _, _| cell.set(bounds),
            move |bounds, _, w, cx| {
                let left = f32::from(bounds.left());
                let top = f32::from(bounds.top()) + 6.;
                let gutter = 56.;
                let width = f32::from(bounds.size.width) - gutter;
                let height = f32::from(bounds.size.height) - 8.;
                let bottom = top + height;
                let y_of = |v: f64| bottom - ((v / scale).clamp(0., 1.) as f32) * height;
                let x_of = |at: f32| left + at * width;
                for frac in [0., 0.5, 1.] {
                    let y = (bottom - frac * height).round();
                    w.paint_quad(gpui::fill(
                        Bounds::new(point(px(left), px(y)), size(px(width), px(1.))),
                        t.border.opacity(if frac == 0. { 1. } else { 0.55 }),
                    ));
                    let label = format!("{} {unit}", fmt_axis(scale * frac as f64));
                    let shift = 13. - 12. * frac;
                    paint_text(
                        w,
                        cx,
                        &label,
                        point(px(left + width + 8.), px(y - shift)),
                        t.subtle,
                        10.,
                        ui,
                        None,
                    );
                }
                if let Some(b) = budget {
                    let y = y_of(b).round() + 0.5;
                    let mut dash = PathBuilder::stroke(px(1.)).dash_array(&[px(4.), px(3.)]);
                    dash.move_to(point(px(left), px(y)));
                    dash.line_to(point(px(left + width), px(y)));
                    if let Ok(path) = dash.build() {
                        w.paint_path(path, t.warn.opacity(0.8));
                    }
                    paint_text(
                        w,
                        cx,
                        &format!("{} budget", ms(b)),
                        point(px(left + 4.), px(y - 15.)),
                        t.warn,
                        10.,
                        ui,
                        None,
                    );
                }
                if let [first, .., last] = points[..] {
                    let mut area = PathBuilder::fill();
                    area.move_to(point(px(x_of(first.0)), px(bottom)));
                    for (at, v) in &points {
                        area.line_to(point(px(x_of(*at)), px(y_of(*v))));
                    }
                    area.line_to(point(px(x_of(last.0)), px(bottom)));
                    area.close();
                    if let Ok(path) = area.build() {
                        w.paint_path(path, color.opacity(0.14));
                    }
                    let mut line = PathBuilder::stroke(px(1.5));
                    for (i, (at, v)) in points.iter().enumerate() {
                        let p = point(px(x_of(*at)), px(y_of(*v)));
                        if i == 0 {
                            line.move_to(p)
                        } else {
                            line.line_to(p)
                        }
                    }
                    if let Ok(path) = line.build() {
                        w.paint_path(path, color);
                    }
                }
                if let Some(frac) = hover
                    && !points.is_empty()
                {
                    let x = left + frac * width;
                    w.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(x.round()), px(top - 4.)),
                            size(px(1.), px(height + 8.)),
                        ),
                        t.muted.opacity(0.6),
                    ));
                    if let Some((at, v)) = nearest(frac, &points) {
                        let (cx0, cy) = (x_of(at), y_of(v));
                        w.paint_quad(
                            gpui::fill(
                                Bounds::new(point(px(cx0 - 4.), px(cy - 4.)), size(px(8.), px(8.))),
                                color,
                            )
                            .corner_radii(4.)
                            .border_widths(1.5)
                            .border_color(t.surface),
                        );
                    }
                }
            },
        )
    }
    /// A metric's readings as `(position across the chart, value)`.
    fn readings(&self, key: &str) -> Vec<(f32, f64)> {
        if let Some(file) = &self.recordings.opened {
            let (a, z) = self.timeline.total();
            return file
                .samples
                .iter()
                .filter(|s| s.at_ms >= a && s.at_ms <= z)
                .filter_map(|s| {
                    let v = s.get(key)?;
                    let v = if key.ends_with("Bytes") {
                        v / 1048576.
                    } else {
                        v
                    };
                    Some((((s.at_ms - a) / (z - a)) as f32, v))
                })
                .collect();
        }
        let all = series(&self.model, key);
        let shown = &all[all.len().saturating_sub(LIVE)..];
        shown
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let back = (shown.len() - 1 - i) as f32 / (LIVE - 1) as f32;
                (1. - back, *v)
            })
            .collect()
    }
    fn monitor(&self, cx: &Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let file = self.recordings.opened.as_ref();
        if file.is_some_and(|f| f.samples.is_empty()) {
            return self
                .empty(
                    Icon::Activity,
                    "No monitor samples",
                    "This recording was saved without them. Its frames are in Timeline.",
                )
                .id("monitor");
        }
        let budget = match file {
            Some(file) => file.samples.iter().rev().find_map(|s| s.budget_ms),
            None => self.model.perf.back().and_then(|p| p["budgetMs"].as_f64()),
        }
        .unwrap_or(BUDGET_MS);
        let metrics = [
            Metric {
                key: "avgMs",
                label: "Frame time",
                unit: "ms",
                color: t.series[0],
                floor: budget * 2.,
            },
            Metric {
                key: "fps",
                label: "Frame rate",
                unit: "fps",
                color: t.series[1],
                floor: 60.,
            },
            Metric {
                key: "workP50Ms",
                label: "Main-thread work",
                unit: "ms",
                color: t.series[2],
                floor: 4.,
            },
            Metric {
                key: "jsHeapBytes",
                label: "JS heap",
                unit: "MB",
                color: t.series[3],
                floor: 8.,
            },
            Metric {
                key: "residentBytes",
                label: "Resident memory",
                unit: "MB",
                color: t.series[0],
                floor: 64.,
            },
            Metric {
                key: "gpuBytes",
                label: "GPU memory",
                unit: "MB",
                color: t.series[4],
                floor: 16.,
            },
        ];
        let mut rows = column().flex_1().min_h_0();
        for m in &metrics {
            let points = self.readings(m.key);
            let peak = points.iter().map(|p| p.1).fold(0., f64::max);
            let scale = self.scale(m.key, peak, m.floor);
            let shown = self
                .timeline
                .chart_x
                .and_then(|f| nearest(f, &points))
                .or(points.last().copied())
                .map(|p| p.1);
            let stats = (!points.is_empty()).then(|| {
                let avg = points.iter().map(|p| p.1).sum::<f64>() / points.len() as f64;
                format!(
                    "avg {}  ·  max {}",
                    fmt_value(avg, m.unit),
                    fmt_value(peak, m.unit)
                )
            });
            rows =
                rows.child(
                    row()
                        .flex_1()
                        .min_h(px(56.))
                        .items_stretch()
                        .border_b_1()
                        .border_color(t.border)
                        .child(
                            column()
                                .w(px(188.))
                                .flex_none()
                                .px_3()
                                .justify_center()
                                .gap(px(2.))
                                .border_r_1()
                                .border_color(t.border)
                                .child(
                                    row()
                                        .gap_2()
                                        .child(div().size(px(8.)).rounded(px(2.)).bg(m.color))
                                        .child(div().text_color(t.muted).child(m.label)),
                                )
                                .child(
                                    row()
                                        .gap_1()
                                        .items_baseline()
                                        .child(
                                            div()
                                                .text_size(px(18.))
                                                .line_height(px(24.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if shown.is_some() {
                                                    t.text
                                                } else {
                                                    t.subtle
                                                })
                                                .child(match shown {
                                                    Some(v) => fmt_value(v, ""),
                                                    None => "—".into(),
                                                }),
                                        )
                                        .when(shown.is_some(), |r| {
                                            r.child(div().text_color(t.muted).child(m.unit))
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(t.subtle)
                                        .truncate()
                                        .child(stats.unwrap_or_else(|| {
                                            "Not reported on this platform".into()
                                        })),
                                ),
                        )
                        .child(
                            div().flex_1().min_w_0().px_2().child(
                                self.chart(m, points, (m.key == "avgMs").then_some(budget), scale)
                                    .size_full(),
                            ),
                        ),
                );
        }
        let labels = if file.is_some() {
            let (a, z) = self.timeline.total();
            [0., 1. / 3., 2. / 3., 1.].map(|part| ms((z - a) * part))
        } else {
            ["−30 s", "−20 s", "−10 s", "now"].map(String::from)
        };
        let axis = row()
            .h(px(20.))
            .flex_none()
            .child(div().w(px(188.)).flex_none())
            .child(
                row()
                    .flex_1()
                    .pl_2()
                    .pr(px(64.))
                    .justify_between()
                    .text_size(px(10.))
                    .text_color(t.subtle)
                    .children(labels),
            );
        column()
            .id("monitor")
            .flex_1()
            .min_h_0()
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                let b = v.timeline.chart.get();
                let x =
                    f32::from(e.position.x - b.left()) / (f32::from(b.size.width) - 56.).max(1.);
                let frac = (0.0..=1.0).contains(&x).then_some(x);
                if frac != v.timeline.chart_x {
                    v.timeline.chart_x = frac;
                    cx.notify()
                }
            }))
            .on_hover(cx.listener(|v, over: &bool, _, cx| {
                if !*over {
                    v.timeline.chart_x = None;
                    cx.notify()
                }
            }))
            .child(rows)
            .child(axis)
    }
    pub fn performance(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let status = self.tools.get("trace");
        let recording = status["recording"] == true && self.recordings.opened.is_none();
        let tl = &self.timeline;
        let has = !tl.frames.is_empty();
        let record = self.offline.is_none() && !self.standalone;
        let mut bar = self.toolbar().when(record, |b| {
            b.child(
                self.tip(
                    self.labeled(
                        if recording { Icon::Stop } else { Icon::Record },
                        if recording { "Stop" } else { "Record" },
                        request(
                            "trace",
                            if recording {
                                "recording-stop"
                            } else {
                                "recording-start"
                            },
                        ),
                        cx,
                    )
                    .text_color(t.error),
                    if recording {
                        "Stop recording and analyze"
                    } else {
                        "Record frames, spans and markers"
                    },
                ),
            )
            .child(self.divider())
        });
        if recording {
            bar = bar.child(self.labeled(
                Icon::Flag,
                "Add marker",
                Action::Prompt(
                    "Marker label",
                    json!({"cmd":"trace","op":"mark"}),
                    "Checkpoint".into(),
                ),
                cx,
            ))
        }
        bar = bar
            .child(self.chip("Monitor", tl.live, Action::Perf(PerfOp::Live(true)), cx))
            .child(self.chip("Timeline", !tl.live, Action::Perf(PerfOp::Live(false)), cx))
            .child(div().flex_1());
        if recording {
            bar = bar.child(
                row()
                    .gap_2()
                    .text_color(t.error)
                    .child(div().size(px(8.)).rounded(px(4.)).bg(t.error))
                    .child(format!(
                        "Recording · {} frames",
                        count(&status["frameCount"]).max(tl.frames.len() as u64)
                    )),
            );
        } else if !tl.live && has {
            let (a, z) = tl.visible();
            let (ta, tz) = tl.total();
            bar = bar
                .child(
                    div()
                        .text_color(t.muted)
                        .mr_2()
                        .child(format!("{} of {}", ms(z - a), ms(tz - ta))),
                )
                .child(self.tip_key(self.icon_button(Icon::ZoomOut, "Zoom out", Action::Perf(PerfOp::ZoomOut), cx), "Zoom out", Some("Ctrl+wheel")))
                .child(self.tip_key(self.icon_button(Icon::ZoomIn, "Zoom in", Action::Perf(PerfOp::ZoomIn), cx), "Zoom in", Some("Ctrl+wheel")))
                .child(self.tip(self.icon_button(Icon::Fit, "Show the whole recording", Action::Perf(PerfOp::Fit), cx), "Show the whole recording"))
                .child(self.tip(
                    self.icon_button(Icon::Info, "Timeline controls", Action::Perf(PerfOp::Fit), cx),
                    "Drag to select a range · Shift+drag or middle-drag to pan · Ctrl+wheel to zoom · click a frame to zoom to it",
                ));
        }
        if !recording {
            bar = bar.child(self.recording_buttons(cx));
        }
        let out = fill().child(bar).children(self.recording_strips(cx));
        if tl.live {
            return out.child(self.monitor(cx));
        }
        if recording && !has {
            return out.child(self.empty(
                Icon::Activity,
                "Recording",
                "Interact with the app, add markers at moments worth finding again, then stop to analyze the frames.",
            ));
        }
        if !has {
            return out.child(self.empty(
                Icon::Activity,
                "No recording yet",
                if record {
                    "Record while you interact with the app. The timeline shows every frame, its main-thread spans, GPU submission and your markers."
                } else {
                    "Open a saved recording to see its frames, spans, markers and monitor samples."
                },
            ));
        }
        out.child(self.overview(cx))
            .child(
                column()
                    .flex_1()
                    .min_h(px(160.))
                    .border_t_1()
                    .border_color(t.border)
                    .child(self.tracks(cx)),
            )
            .when(tl.truncated, |c| {
                c.child(
                    row()
                        .px_3()
                        .h(px(24.))
                        .gap_2()
                        .bg(t.warn.opacity(0.08))
                        .text_color(t.warn)
                        .child(icon(Icon::Warning).size(px(14.)))
                        .child("This range has more spans than can be shown at once. Zoom in to see all of them."),
                )
            })
            .child(self.perf_details(cx))
    }
    fn perf_details(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let tl = &self.timeline;
        let mut tabs = row().h_full();
        for (i, name) in TABS.iter().enumerate() {
            let selected = tl.tab == i;
            tabs = tabs.child(
                self.clickable(
                    SharedString::from(format!("perf-tab-{name}")),
                    Action::Perf(PerfOp::Tab(i)),
                    cx,
                )
                .aria_label(*name)
                .role(Role::Tab)
                .aria_selected(selected)
                .relative()
                .h_full()
                .px_3()
                .rounded(px(0.))
                .text_color(if selected { t.text } else { t.muted })
                .child(*name)
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_2()
                        .right_2()
                        .h(px(2.))
                        .when(selected, |b| b.bg(t.accent)),
                ),
            )
        }
        let (a, z) = tl.range_or_view();
        let origin = tl.total().0;
        let header = row()
            .h(px(32.))
            .flex_none()
            .pr_2()
            .border_y_1()
            .border_color(t.border)
            .bg(t.bar)
            .child(tabs)
            .child(div().flex_1())
            .child(div().text_color(t.muted).child(format!(
                "{} {} – {}",
                if tl.range.is_some() {
                    "Selection"
                } else {
                    "Range"
                },
                ms(a - origin),
                ms(z - origin)
            )))
            .when(tl.range.is_some(), |r| {
                r.child(self.tip(
                    self.icon_button(
                        Icon::Close,
                        "Clear selection",
                        Action::Perf(PerfOp::ClearRange),
                        cx,
                    ),
                    "Clear selection",
                ))
            });
        let body = match tl.tab {
            0 => self.perf_summary(),
            1 => self.bottom_up(cx),
            _ => self.call_tree(cx),
        };
        column()
            .h(relative(0.4))
            .min_h(px(150.))
            .flex_shrink_0()
            .child(header)
            .child(self.scroll_item(
                ["perf-summary", "perf-bottom-up", "perf-call-tree"][tl.tab.min(2)],
                &if tl.tab == 0 {
                    format!("{:?}", tl.selected)
                } else {
                    String::new()
                },
                div().child(body),
            ))
    }
    fn in_range(&self) -> impl Iterator<Item = &crate::timeline::SpanRow> {
        let (a, z) = self.timeline.range_or_view();
        self.timeline
            .spans
            .iter()
            .filter(move |s| s.start + s.dur >= a && s.start <= z)
    }
    fn stat(&self, label: &str, value: String) -> Div {
        let t = self.theme;
        column()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(t.muted)
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.selectable(value)),
            )
    }
    fn perf_summary(&self) -> Div {
        let t = self.theme;
        let tl = &self.timeline;
        if let Some(Hit::Span(i)) = tl.selected
            && let Some(s) = tl.spans.get(i)
        {
            let parent = s.parent.and_then(|p| tl.spans.iter().find(|x| x.id == p));
            let children = tl.spans.iter().filter(|x| x.parent == Some(s.id)).count();
            return column()
                .p_3()
                .gap_3()
                .child(
                    row()
                        .gap_2()
                        .child(
                            div()
                                .size(px(10.))
                                .rounded(px(2.))
                                .bg(category_color(&t, &s.category)),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(13.))
                                .child(self.selectable(s.name.clone())),
                        )
                        .child(self.badge(category_label(&s.category).to_owned(), t.muted)),
                )
                .child(
                    row()
                        .gap_6()
                        .child(self.stat("Total time", ms(s.dur)))
                        .child(self.stat("Self time", ms(s.self_ms)))
                        .child(self.stat("Start", ms(s.start - tl.total().0)))
                        .child(self.stat("Frame", s.frame.to_string()))
                        .child(self.stat("Children", children.to_string())),
                )
                .when_some(parent, |c, p| {
                    c.child(self.pair("Called from", p.name.clone()))
                })
                .when_some(s.site.clone(), |c, site| c.child(self.pair("Source", site)));
        }
        if let Some(Hit::Frame(i)) = tl.selected
            && let Some(f) = tl.frames.get(i)
        {
            let total: f64 = f.categories.iter().map(|c| c.1).sum::<f64>().max(1e-9);
            return column()
                .p_3()
                .gap_3()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.))
                        .child(format!("Frame {}", f.id)),
                )
                .child(
                    row()
                        .gap_6()
                        .child(self.stat("Busy", ms(f.cpu)))
                        .child(self.stat("Until next frame", ms(f.dur)))
                        .child(self.stat("Start", ms(f.start - tl.total().0)))
                        .child(self.stat(
                            "Budget",
                            if f.cpu > BUDGET_MS {
                                format!("+{}", ms(f.cpu - BUDGET_MS))
                            } else {
                                "Met".into()
                            },
                        )),
                )
                .child(self.breakdown(
                    f.categories.iter().map(|(c, v)| (c.clone(), *v)).collect(),
                    total,
                ));
        }
        let (a, z) = tl.range_or_view();
        let frames: Vec<f64> = tl
            .frames
            .iter()
            .filter(|f| f.start + f.dur >= a && f.start <= z)
            .map(|f| f.cpu)
            .collect();
        let mut sorted = frames.clone();
        sorted.sort_by(f64::total_cmp);
        let p95 = sorted
            .get(((sorted.len() as f64 * 0.95).ceil() as usize).saturating_sub(1))
            .copied()
            .unwrap_or_default();
        let mut by: HashMap<String, f64> = HashMap::new();
        for s in self.in_range() {
            let overlap = (s.start + s.dur).min(z) - s.start.max(a);
            let share = if s.dur > 0. {
                (overlap / s.dur).clamp(0., 1.)
            } else {
                1.
            };
            *by.entry(s.category.clone()).or_default() += s.self_ms * share;
        }
        let total = (z - a).max(1e-9);
        column()
            .p_3()
            .gap_3()
            .child(
                row()
                    .gap_6()
                    .child(self.stat("Duration", ms(z - a)))
                    .child(self.stat("Frames", frames.len().to_string()))
                    .child(self.stat(
                        "Average busy",
                        if frames.is_empty() {
                            "—".into()
                        } else {
                            ms(frames.iter().sum::<f64>() / frames.len() as f64)
                        },
                    ))
                    .child(self.stat(
                        "95th percentile busy",
                        if frames.is_empty() {
                            "—".into()
                        } else {
                            ms(p95)
                        },
                    ))
                    .child(
                        self.stat(
                            "Over budget",
                            frames
                                .iter()
                                .filter(|d| **d > BUDGET_MS)
                                .count()
                                .to_string(),
                        ),
                    ),
            )
            .child(self.breakdown(by.into_iter().collect(), total))
    }
    fn breakdown(&self, mut parts: Vec<(String, f64)>, total: f64) -> Div {
        let t = self.theme;
        parts.retain(|p| p.1 > 0.0005);
        parts.sort_by(|a, b| b.1.total_cmp(&a.1));
        let busy: f64 = parts.iter().map(|p| p.1).sum();
        let idle = (total - busy).max(0.);
        let mut bar = row()
            .h(px(10.))
            .w_full()
            .rounded(px(3.))
            .overflow_hidden()
            .bg(t.hover);
        for (c, v) in &parts {
            bar = bar.child(
                div()
                    .h_full()
                    .w(relative((v / total.max(busy)) as f32))
                    .bg(category_color(&t, c)),
            )
        }
        let mut legend = column().gap(px(2.));
        for (c, v) in parts
            .iter()
            .map(|(c, v)| (Some(c.as_str()), *v))
            .chain((idle > 0.).then_some((None, idle)))
        {
            legend = legend.child(
                row()
                    .h(px(20.))
                    .gap_2()
                    .child(div().size(px(8.)).rounded(px(2.)).bg(match c {
                        Some(c) => category_color(&t, c),
                        None => t.hover,
                    }))
                    .child(div().w(px(140.)).text_color(t.text).child(
                        self.selectable(c.map_or("Idle / untracked", category_label).to_owned()),
                    ))
                    .child(
                        div()
                            .w(px(84.))
                            .text_right()
                            .font_family(t.mono)
                            .child(self.selectable(ms(v))),
                    )
                    .child(
                        div()
                            .w(px(56.))
                            .text_right()
                            .text_color(t.muted)
                            .font_family(t.mono)
                            .child(self.selectable(format!("{:.1}%", v / total.max(busy) * 100.))),
                    ),
            )
        }
        column().gap_2().max_w(px(560.)).child(bar).child(legend)
    }
    fn table_head(&self, columns: &[(&str, f32, bool)], cx: &Context<Self>) -> Div {
        let t = self.theme;
        let (sort, desc) = self.timeline.sort;
        let mut head = row()
            .h(px(24.))
            .px_2()
            .bg(t.bar)
            .border_b_1()
            .border_color(t.border)
            .text_color(t.muted)
            .text_size(px(11.));
        for (i, (name, width, right)) in columns.iter().enumerate() {
            let cell = self
                .clickable(
                    SharedString::from(format!("perf-col-{name}")),
                    Action::Perf(PerfOp::Sort(i)),
                    cx,
                )
                .aria_label(SharedString::from(name.to_string()))
                .h_full()
                .px_1()
                .gap_1()
                .rounded(px(0.))
                .when(*right, |c| c.justify_end())
                .when(*width > 0., |c| c.w(px(*width)).flex_none())
                .when(*width == 0., |c| c.flex_1())
                .text_color(if sort == i { t.text } else { t.muted })
                .child(SharedString::from(name.to_string()))
                .when(sort == i, |c| {
                    c.child(icon(if desc { Icon::ArrowDown } else { Icon::ArrowUp }).size(px(12.)))
                });
            head = head.child(cell);
        }
        head
    }
    fn bottom_up(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        type Totals = (f64, f64, usize, Option<String>);
        let mut groups: HashMap<(String, String), Totals> = HashMap::new();
        for s in self.in_range() {
            let e = groups
                .entry((s.name.clone(), s.category.clone()))
                .or_insert((0., 0., 0, s.site.clone()));
            e.0 += s.self_ms;
            e.1 += s.dur;
            e.2 += 1;
        }
        let mut rows: Vec<_> = groups.into_iter().collect();
        let (sort, desc) = self.timeline.sort;
        rows.sort_by(|a, b| {
            let o = match sort {
                0 => a.1 .0.total_cmp(&b.1 .0),
                1 => a.1 .1.total_cmp(&b.1 .1),
                2 => a.1 .2.cmp(&b.1 .2),
                _ => b.0 .0.cmp(&a.0 .0),
            };
            if desc {
                o.reverse()
            } else {
                o
            }
        });
        if rows.is_empty() {
            return self.empty(
                Icon::Activity,
                "No activity in this range",
                "Select a busier range or zoom out.",
            );
        }
        let peak = rows.iter().map(|r| r.1 .0).fold(1e-9, f64::max);
        let mut table = column().child(self.table_head(
            &[
                ("Self time", 132., true),
                ("Total time", 96., true),
                ("Calls", 64., true),
                ("Activity", 0., false),
            ],
            cx,
        ));
        for ((name, category), (self_ms, total, calls, site)) in rows.into_iter().take(300) {
            table = table.child(
                row()
                    .h(px(22.))
                    .px_2()
                    .border_b_1()
                    .border_color(t.border.opacity(0.6))
                    .hover(|s| s.bg(t.hover))
                    .font_family(t.mono)
                    .child(
                        div()
                            .w(px(132.))
                            .flex_none()
                            .relative()
                            .px_1()
                            .text_right()
                            .child(
                                div()
                                    .absolute()
                                    .top(px(4.))
                                    .bottom(px(4.))
                                    .right_0()
                                    .w(relative((self_ms / peak) as f32))
                                    .rounded(px(2.))
                                    .bg(category_color(&t, &category).opacity(0.3)),
                            )
                            .child(self.selectable(ms(self_ms))),
                    )
                    .child(
                        div()
                            .w(px(96.))
                            .flex_none()
                            .px_1()
                            .text_right()
                            .text_color(t.muted)
                            .child(self.selectable(ms(total))),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .flex_none()
                            .px_1()
                            .text_right()
                            .text_color(t.muted)
                            .child(self.selectable(calls.to_string())),
                    )
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .px_1()
                            .gap_2()
                            .font_family(t.ui)
                            .child(
                                div()
                                    .size(px(8.))
                                    .flex_none()
                                    .rounded(px(2.))
                                    .bg(category_color(&t, &category)),
                            )
                            .child(div().truncate().child(self.selectable(name)))
                            .when_some(site, |r, s| {
                                r.child(
                                    div()
                                        .flex_none()
                                        .text_color(t.subtle)
                                        .child(self.selectable(s)),
                                )
                            }),
                    ),
            )
        }
        table
    }
    fn call_tree(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let (nodes, mut roots) = call_nodes(self.in_range());
        if roots.is_empty() {
            return self.empty(
                Icon::Activity,
                "No activity in this range",
                "Select a busier range or zoom out.",
            );
        }
        let total = roots.iter().map(|&r| nodes[r].total).sum::<f64>().max(1e-9);
        let mut table = column().child(self.table_head(
            &[
                ("Total time", 132., true),
                ("Self time", 96., true),
                ("Calls", 64., true),
                ("Activity", 0., false),
            ],
            cx,
        ));
        let (sort, desc) = self.timeline.sort;
        let order = |list: &mut Vec<usize>| {
            list.sort_by(|&a, &b| {
                let (a, b) = (&nodes[a], &nodes[b]);
                let o = match sort {
                    1 => a.self_ms.total_cmp(&b.self_ms),
                    2 => a.count.cmp(&b.count),
                    3 => b.name.cmp(a.name),
                    _ => a.total.total_cmp(&b.total),
                };
                if desc {
                    o.reverse()
                } else {
                    o
                }
            })
        };
        order(&mut roots);
        let mut stack: Vec<_> = roots.into_iter().rev().map(|r| (r, 0)).collect();
        let mut shown = 0;
        while let Some((at, depth)) = stack.pop() {
            if shown > 400 {
                break;
            }
            shown += 1;
            let n = &nodes[at];
            let open = (depth == 0) != self.timeline.open.contains(&n.key);
            let branch = !n.children.is_empty();
            table = table.child(
                row()
                    .h(px(22.))
                    .px_2()
                    .border_b_1()
                    .border_color(t.border.opacity(0.6))
                    .hover(|s| s.bg(t.hover))
                    .font_family(t.mono)
                    .child(div().w(px(132.)).flex_none().px_1().text_right().child(
                        self.selectable(format!(
                            "{}  {:>5.1}%",
                            ms(n.total),
                            n.total / total * 100.
                        )),
                    ))
                    .child(
                        div()
                            .w(px(96.))
                            .flex_none()
                            .px_1()
                            .text_right()
                            .text_color(t.muted)
                            .child(self.selectable(ms(n.self_ms))),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .flex_none()
                            .px_1()
                            .text_right()
                            .text_color(t.muted)
                            .child(self.selectable(n.count.to_string())),
                    )
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .pl(px(4. + depth as f32 * 14.))
                            .gap_1()
                            .font_family(t.ui)
                            .child(if branch {
                                self.clickable(
                                    SharedString::from(format!("tree-{:x}", n.key)),
                                    Action::Perf(PerfOp::Open(n.key)),
                                    cx,
                                )
                                .aria_label(if open { "Collapse" } else { "Expand" })
                                .size(px(16.))
                                .flex_none()
                                .justify_center()
                                .border_0()
                                .text_color(t.subtle)
                                .child(
                                    icon(if open {
                                        Icon::ChevronDown
                                    } else {
                                        Icon::ChevronRight
                                    })
                                    .size(px(12.)),
                                )
                                .into_any_element()
                            } else {
                                div().w(px(16.)).flex_none().into_any_element()
                            })
                            .child(
                                div()
                                    .size(px(8.))
                                    .flex_none()
                                    .rounded(px(2.))
                                    .bg(category_color(&t, n.category)),
                            )
                            .child(
                                div()
                                    .ml_1()
                                    .truncate()
                                    .child(self.selectable(n.name.to_owned())),
                            ),
                    ),
            );
            if open && branch {
                let mut kids = n.children.clone();
                order(&mut kids);
                stack.extend(kids.into_iter().rev().map(|k| (k, depth + 1)));
            }
        }
        table
    }
}

fn nearest(frac: f32, points: &[(f32, f64)]) -> Option<(f32, f64)> {
    let away = |p: &(f32, f64)| (p.0 - frac).abs();
    points
        .iter()
        .copied()
        .min_by(|a, b| away(a).total_cmp(&away(b)))
        .filter(|p| away(p) < 0.02)
}
fn fmt_axis(v: f64) -> String {
    if v >= 100. || v.fract() == 0. {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}
fn fmt_value(v: f64, unit: &str) -> String {
    let n = if v >= 100. {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    };
    if unit.is_empty() {
        n
    } else {
        format!("{n} {unit}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deep_chain_of_long_names_costs_a_row_per_call() {
        let long = "n".repeat(1024);
        let span = |id: u64, parent: Option<u64>, depth: usize, name: String| SpanRow {
            id,
            parent,
            frame: 1,
            category: "js".into(),
            name,
            start: 0.,
            dur: 1.,
            self_ms: 1.,
            depth,
            gpu: None,
            site: None,
        };
        let (chains, deep) = (150, 129);
        let spans: Vec<SpanRow> = (0..2 * chains)
            .flat_map(|chain| {
                let first = chain * deep;
                (0..deep).map(move |d| (chain, first, d))
            })
            .map(|(chain, first, d)| {
                // Every chain comes twice, under a name of its own.
                let name = format!("{}{long}", if d == 0 { chain % chains } else { d });
                span(first + d, (d > 0).then(|| first + d - 1), d as usize, name)
            })
            .rev()
            .collect();
        let (nodes, roots) = call_nodes(spans.iter());
        assert_eq!((nodes.len(), roots.len()), (19350, 150));
        assert!(nodes.iter().all(|n| (n.count, n.total) == (2, 2.)));
        let keys: HashSet<u64> = nodes.iter().map(|n| n.key).collect();
        assert_eq!(keys.len(), nodes.len());
        let mut at = roots[0];
        for _ in 1..deep {
            assert_eq!(nodes[at].children.len(), 1);
            at = nodes[at].children[0]
        }
        assert!(nodes[at].children.is_empty());

        let some = spans.iter().filter(|s| s.depth < 3);
        assert!(call_nodes(some).0.iter().all(|n| keys.contains(&n.key)));
    }
}
