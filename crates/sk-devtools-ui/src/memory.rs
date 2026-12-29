use super::*;
use std::collections::HashMap;

pub struct MemoryView {
    pub regions: (usize, bool),
    pub allocations: (usize, bool),
    pub open: HashSet<String>,
    pub snapshots: Vec<Value>,
    pub base: Option<usize>,
}
impl Default for MemoryView {
    fn default() -> Self {
        Self {
            regions: (1, true),
            allocations: (1, true),
            open: HashSet::new(),
            snapshots: vec![],
            base: None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum MemOp {
    SortRegions(usize),
    SortAllocations(usize),
    Open(String),
    Base(Option<usize>),
}

struct Site {
    category: String,
    site: String,
    live: f64,
    allocated: f64,
    freed: f64,
    count: f64,
    classes: usize,
}

fn sites(data: &Value) -> Vec<Site> {
    let mut by: HashMap<(String, String), Site> = HashMap::new();
    for r in array(&data["rows"]) {
        let key = (text(&r["category"]), text(&r["site"]));
        let site = by.entry(key.clone()).or_insert(Site {
            category: key.0,
            site: key.1,
            live: 0.,
            allocated: 0.,
            freed: 0.,
            count: 0.,
            classes: 0,
        });
        site.live += r["liveBytes"].as_f64().unwrap_or_default();
        site.allocated += r["allocatedBytes"].as_f64().unwrap_or_default();
        site.freed += r["freedBytes"].as_f64().unwrap_or_default();
        site.count += r["allocations"].as_f64().unwrap_or_default();
        site.classes += 1;
    }
    by.into_values().collect()
}
fn mb(v: &Value) -> Option<f64> {
    v.as_f64().map(|n| n * 1048576.)
}

impl Inspector {
    pub fn mem_op(&mut self, op: MemOp) {
        let m = &mut self.memory;
        let flip = |s: &mut (usize, bool), i: usize| {
            *s = if s.0 == i { (i, !s.1) } else { (i, true) };
        };
        match op {
            MemOp::SortRegions(i) => flip(&mut m.regions, i),
            MemOp::SortAllocations(i) => flip(&mut m.allocations, i),
            MemOp::Open(k) => {
                if !m.open.remove(&k) {
                    m.open.insert(k);
                }
            }
            MemOp::Base(b) => m.base = b,
        }
    }
    fn card(&self, label: &str, value: Option<f64>, note: String, color: Hsla) -> Div {
        let t = self.theme;
        column()
            .flex_1()
            .min_w(px(150.))
            .p_3()
            .gap_1()
            .rounded(px(6.))
            .border_1()
            .border_color(t.border)
            .bg(t.surface)
            .child(
                row()
                    .gap_2()
                    .child(div().size(px(8.)).rounded(px(2.)).bg(color))
                    .child(div().text_color(t.muted).child(label.to_owned())),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if value.is_some() { t.text } else { t.subtle })
                    .child(self.selectable(value.map_or("—".into(), bytes))),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(t.subtle)
                    .truncate()
                    .child(self.selectable(if value.is_some() {
                        note
                    } else {
                        "Not reported on this platform".into()
                    })),
            )
    }
    fn section(&self, title: &str, aside: Option<String>) -> Div {
        let t = self.theme;
        row()
            .pt_4()
            .pb_2()
            .gap_2()
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            )
            .when_some(aside, |r, a| {
                r.child(div().text_color(t.subtle).child(self.selectable(a)))
            })
    }
    pub fn sort_head(
        &self,
        columns: &[(&str, f32, bool)],
        sort: (usize, bool),
        op: impl Fn(usize) -> Action,
        cx: &Context<Self>,
    ) -> Div {
        let t = self.theme;
        let mut head = row()
            .h(px(26.))
            .px_2()
            .bg(t.bar)
            .border_b_1()
            .border_color(t.border)
            .text_size(px(11.));
        for (i, (name, width, right)) in columns.iter().enumerate() {
            head = head.child(
                self.clickable(
                    SharedString::from(format!("mem-col-{name}-{}", columns.len())),
                    op(i),
                    cx,
                )
                .aria_label(SharedString::from(name.to_string()))
                .h_full()
                .px_1()
                .gap_1()
                .rounded(px(0.))
                .when(*right, |c| c.justify_end())
                .when(*width > 0., |c| c.w(px(*width)).flex_none())
                .when(*width == 0., |c| c.flex_1().min_w_0())
                .text_color(if sort.0 == i { t.text } else { t.muted })
                .child(SharedString::from(name.to_string()))
                .when(sort.0 == i, |c| {
                    c.child(
                        icon(if sort.1 {
                            Icon::ArrowDown
                        } else {
                            Icon::ArrowUp
                        })
                        .size(px(12.)),
                    )
                }),
            );
        }
        head
    }
    fn regions(&self, m: &Value, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let b = &m["breakdown"];
        let mut cats: Vec<&Value> = array(&b["categories"]).iter().collect();
        let total = b["totalBytes"].as_f64().unwrap_or_default().max(1.);
        let (sort, desc) = self.memory.regions;
        cats.sort_by(|x, y| {
            let o = match sort {
                0 => text(&y["label"]).cmp(&text(&x["label"])),
                3 => x["residentBytes"]
                    .as_f64()
                    .unwrap_or(-1.)
                    .total_cmp(&y["residentBytes"].as_f64().unwrap_or(-1.)),
                _ => x["bytes"]
                    .as_f64()
                    .unwrap_or_default()
                    .total_cmp(&y["bytes"].as_f64().unwrap_or_default()),
            };
            if desc {
                o.reverse()
            } else {
                o
            }
        });
        let color = |i: usize| t.series[i % t.series.len()];
        let order: Vec<String> = array(&b["categories"])
            .iter()
            .map(|c| text(&c["key"]))
            .collect();
        let color_of = |c: &Value| {
            color(
                order
                    .iter()
                    .position(|k| *k == text(&c["key"]))
                    .unwrap_or(0),
            )
        };
        let mut bar = row()
            .h(px(12.))
            .w_full()
            .rounded(px(3.))
            .overflow_hidden()
            .bg(t.hover);
        for c in array(&b["categories"]) {
            let n = c["bytes"].as_f64().unwrap_or_default();
            bar = bar.child(
                div()
                    .h_full()
                    .w(relative((n / total).min(1.) as f32))
                    .bg(color_of(c))
                    .border_r_1()
                    .border_color(t.surface),
            )
        }
        let mut table = column()
            .rounded(px(6.))
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .child(self.sort_head(
                &[
                    ("Region", 0., false),
                    ("Size", 96., true),
                    ("Share", 120., true),
                    ("Resident", 96., true),
                ],
                self.memory.regions,
                |i| Action::Mem(MemOp::SortRegions(i)),
                cx,
            ));
        for c in cats {
            let key = text(&c["key"]);
            let n = c["bytes"].as_f64().unwrap_or_default();
            let items = array(&c["items"]);
            let open = self.memory.open.contains(&key);
            let mut line = row()
                .id(SharedString::from(format!("region-{key}")))
                .min_h(px(26.))
                .px_2()
                .border_b_1()
                .border_color(t.border)
                .hover(|s| s.bg(t.hover))
                .child(
                    row()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .px_1()
                        .child(if items.is_empty() {
                            div().w(px(16.)).flex_none().into_any_element()
                        } else {
                            self.clickable(
                                SharedString::from(format!("region-open-{key}")),
                                Action::Mem(MemOp::Open(key.clone())),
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
                        })
                        .child(
                            div()
                                .size(px(8.))
                                .flex_none()
                                .rounded(px(2.))
                                .bg(color_of(c)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .child(self.selectable(text(&c["label"])).on_button()),
                        )
                        .child(
                            div().truncate().text_color(t.subtle).child(
                                self.selectable(text(&c["note"]).replace('—', ""))
                                    .on_button(),
                            ),
                        ),
                )
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .px_1()
                        .text_right()
                        .font_family(t.mono)
                        .child(self.selectable(bytes(n)).on_button()),
                )
                .child(
                    row()
                        .w(px(120.))
                        .flex_none()
                        .px_1()
                        .gap_2()
                        .justify_end()
                        .child(
                            div()
                                .w(px(56.))
                                .h(px(4.))
                                .rounded(px(2.))
                                .bg(t.hover)
                                .child(
                                    div()
                                        .h_full()
                                        .rounded(px(2.))
                                        .w(relative((n / total).min(1.) as f32))
                                        .bg(color_of(c)),
                                ),
                        )
                        .child(
                            div()
                                .w(px(44.))
                                .text_right()
                                .font_family(t.mono)
                                .text_color(t.muted)
                                .child(
                                    self.selectable(format!("{:.1}%", n / total * 100.))
                                        .on_button(),
                                ),
                        ),
                )
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .px_1()
                        .text_right()
                        .font_family(t.mono)
                        .text_color(t.muted)
                        .child(
                            self.selectable(c["residentBytes"].as_f64().map_or("—".into(), bytes))
                                .on_button(),
                        ),
                );
            if items.is_empty() {
                line = line.cursor_default();
            }
            table = table.child(line);
            if open {
                for item in items {
                    table = table.child(
                        row()
                            .h(px(24.))
                            .px_2()
                            .border_b_1()
                            .border_color(t.border.opacity(0.6))
                            .bg(t.sunken)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .pl(px(48.))
                                    .truncate()
                                    .text_color(if item["info"] == true {
                                        t.subtle
                                    } else {
                                        t.text
                                    })
                                    .child(self.selectable(text(&item["label"]))),
                            )
                            .child(
                                div()
                                    .w(px(96.))
                                    .flex_none()
                                    .px_1()
                                    .text_right()
                                    .font_family(t.mono)
                                    .text_color(t.muted)
                                    .child(self.selectable(bytes(
                                        item["bytes"].as_f64().unwrap_or_default(),
                                    ))),
                            )
                            .child(div().w(px(216.)).flex_none()),
                    )
                }
            }
        }
        column().gap_3().child(bar).child(table)
    }
    fn kv_grid(&self, rows: Vec<(&str, String)>) -> Div {
        let t = self.theme;
        let mut grid = row().flex_wrap().gap_x_6().gap_y_2();
        for (k, v) in rows {
            grid = grid.child(
                column()
                    .min_w(px(120.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(t.muted)
                            .child(self.selectable(k.to_owned())),
                    )
                    .child(div().font_family(t.mono).child(self.selectable(v))),
            )
        }
        grid
    }
    fn js_heap(&self, m: &Value) -> Div {
        let t = self.theme;
        let j = &m["jsc"];
        let size = mb(&j["heapSizeMB"]);
        let capacity = mb(&j["heapCapacityMB"]);
        let mut out = column().gap_3();
        if let (Some(size), Some(capacity)) = (size, capacity) {
            out = out.child(
                column()
                    .gap_1()
                    .child(
                        row()
                            .justify_between()
                            .text_color(t.muted)
                            .child(self.selectable(format!("{} used", bytes(size))))
                            .child(self.selectable(format!("{} capacity", bytes(capacity)))),
                    )
                    .child(
                        div().h(px(8.)).rounded(px(4.)).bg(t.hover).child(
                            div()
                                .h_full()
                                .rounded(px(4.))
                                .w(relative((size / capacity.max(1.)).min(1.) as f32))
                                .bg(t.series[3]),
                        ),
                    ),
            );
        }
        out = out.child(self.kv_grid(vec![
                (
                    "Extra memory",
                    mb(&j["extraMemoryMB"]).map_or("—".into(), bytes),
                ),
                ("Objects", text(&j["objects"])),
                ("Protected", text(&j["protected"])),
                ("Globals", text(&j["globals"])),
                ("Idle sweeps", text(&j["idleWork"]["sweeps"])),
                (
                    "Idle work",
                    j["idleWork"]["runLoopMs"]
                        .as_f64()
                        .map_or("—".into(), |v| format!("{v:.1} ms")),
                ),
            ]));
        let gc = &m["gc"];
        if gc.is_object() {
            let before = mb(&gc["before"]["jsc"]["heapSizeMB"]);
            let after = size;
            let peak = before
                .unwrap_or_default()
                .max(after.unwrap_or_default())
                .max(1.);
            let bar = |label: &str, v: Option<f64>, color: Hsla| {
                row()
                    .gap_3()
                    .child(div().w(px(56.)).text_color(t.muted).child(label.to_owned()))
                    .child(
                        div().flex_1().h(px(10.)).rounded(px(3.)).bg(t.hover).child(
                            div()
                                .h_full()
                                .rounded(px(3.))
                                .w(relative((v.unwrap_or_default() / peak) as f32))
                                .bg(color),
                        ),
                    )
                    .child(
                        div()
                            .w(px(84.))
                            .text_right()
                            .font_family(t.mono)
                            .child(self.selectable(v.map_or("—".into(), bytes))),
                    )
            };
            out = out.child(
                column()
                    .gap_2()
                    .p_3()
                    .rounded(px(6.))
                    .bg(t.sunken)
                    .border_1()
                    .border_color(t.border)
                    .child(
                        row()
                            .gap_2()
                            .child(icon(Icon::Gc).size(px(14.)).text_color(t.muted))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Last garbage collection"),
                            )
                            .child(div().text_color(t.subtle).child(self.selectable(format!(
                                "{} ms · freed {} of JS heap and {} private",
                                text(&gc["ms"]),
                                bytes(gc["freedJscHeapBytes"].as_f64().unwrap_or_default()),
                                bytes(gc["freedPrivateBytes"].as_f64().unwrap_or_default())
                            )))),
                    )
                    .child(bar("Before", before, t.series[3].opacity(0.55)))
                    .child(bar("After", after, t.series[3])),
            );
        }
        out
    }
    fn allocations(&self, a: &Value, cx: &Context<Self>) -> Div {
        let t = self.theme;
        if a["available"] == false {
            return column().child(
                self.note("Allocation tracking is not available in this build of the host."),
            );
        }
        if a["session"].as_f64().unwrap_or_default() == 0. {
            return column().child(
                row()
                    .p_3()
                    .gap_3()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(t.border)
                    .child(icon(Icon::Record).text_color(t.error))
                    .child(
                        div()
                            .text_color(t.muted)
                            .child("Record allocations while you interact with the app, then take snapshots to compare live bytes by site."),
                    ),
            );
        }
        let totals = &a["totals"];
        let base = self.memory.base.and_then(|i| self.memory.snapshots.get(i));
        let before: HashMap<(String, String), f64> = base
            .map(|b| {
                sites(b)
                    .into_iter()
                    .map(|s| ((s.category, s.site), s.live))
                    .collect()
            })
            .unwrap_or_default();
        let mut rows = sites(a);
        let (sort, desc) = self.memory.allocations;
        let delta = |s: &Site| {
            s.live
                - before
                    .get(&(s.category.clone(), s.site.clone()))
                    .copied()
                    .unwrap_or_default()
        };
        rows.sort_by(|x, y| {
            let o = match sort {
                0 => y.site.cmp(&x.site),
                1 => x.live.total_cmp(&y.live),
                2 if base.is_some() => delta(x).total_cmp(&delta(y)),
                2 => x.allocated.total_cmp(&y.allocated),
                3 => x.allocated.total_cmp(&y.allocated),
                4 => x.freed.total_cmp(&y.freed),
                _ => x.count.total_cmp(&y.count),
            };
            if desc {
                o.reverse()
            } else {
                o
            }
        });
        let mut snaps = row().gap_1().flex_wrap();
        if !self.memory.snapshots.is_empty() {
            snaps = snaps
                .child(div().text_color(t.muted).mr_1().child("Compare with"))
                .child(self.chip("None", base.is_none(), Action::Mem(MemOp::Base(None)), cx));
            for (i, s) in self.memory.snapshots.iter().enumerate() {
                snaps = snaps.child(self.chip(
                    &format!(
                        "Snapshot {} · {}",
                        i + 1,
                        bytes(s["totals"]["liveBytes"].as_f64().unwrap_or_default())
                    ),
                    self.memory.base == Some(i),
                    Action::Mem(MemOp::Base(Some(i))),
                    cx,
                ));
            }
        }
        let columns: Vec<(&str, f32, bool)> = if base.is_some() {
            vec![
                ("Site", 0., false),
                ("Live", 88., true),
                ("Δ Live", 96., true),
                ("Allocated", 88., true),
                ("Freed", 88., true),
                ("Allocations", 88., true),
            ]
        } else {
            vec![
                ("Site", 0., false),
                ("Live", 88., true),
                ("Allocated", 88., true),
                ("Freed", 88., true),
                ("Allocations", 88., true),
            ]
        };
        let mut table = column()
            .rounded(px(6.))
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .child(self.sort_head(
                &columns,
                self.memory.allocations,
                |i| Action::Mem(MemOp::SortAllocations(i)),
                cx,
            ));
        let num = |v: f64, w: f32, color: Hsla| {
            div()
                .w(px(w))
                .flex_none()
                .px_1()
                .text_right()
                .font_family(t.mono)
                .text_color(color)
                .child(self.selectable(bytes(v)))
        };
        for s in rows.iter().take(200) {
            let d = delta(s);
            table = table.child(
                row()
                    .min_h(px(26.))
                    .px_2()
                    .border_b_1()
                    .border_color(t.border.opacity(0.6))
                    .hover(|st| st.bg(t.hover))
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .px_1()
                            .gap_2()
                            .child(self.badge(s.category.clone(), t.accent))
                            .child(
                                div()
                                    .truncate()
                                    .font_family(t.mono)
                                    .text_size(px(11.))
                                    .child(self.selectable(s.site.clone())),
                            )
                            .when(s.classes > 1, |r| {
                                r.child(
                                    div()
                                        .flex_none()
                                        .text_color(t.subtle)
                                        .text_size(px(11.))
                                        .child(self.selectable(format!("{} sizes", s.classes))),
                                )
                            }),
                    )
                    .child(num(s.live, 88., t.text))
                    .when(base.is_some(), |r| {
                        r.child(
                            div()
                                .w(px(96.))
                                .flex_none()
                                .px_1()
                                .text_right()
                                .font_family(t.mono)
                                .text_color(if d > 0. {
                                    t.error
                                } else if d < 0. {
                                    t.success
                                } else {
                                    t.subtle
                                })
                                .child(self.selectable(format!(
                                    "{}{}",
                                    if d > 0. {
                                        "+"
                                    } else if d < 0. {
                                        "−"
                                    } else {
                                        ""
                                    },
                                    bytes(d.abs())
                                ))),
                        )
                    })
                    .child(num(s.allocated, 88., t.muted))
                    .child(num(s.freed, 88., t.muted))
                    .child(
                        div()
                            .w(px(88.))
                            .flex_none()
                            .px_1()
                            .text_right()
                            .font_family(t.mono)
                            .text_color(t.muted)
                            .child(self.selectable(format!("{:.0}", s.count))),
                    ),
            )
        }
        if rows.is_empty() {
            table = table.child(self.note("No allocations were sampled in this session."));
        }
        column()
            .gap_3()
            .child(self.kv_grid(vec![
                (
                    "Live",
                    bytes(totals["liveBytes"].as_f64().unwrap_or_default()),
                ),
                (
                    "Allocated",
                    bytes(totals["allocatedBytes"].as_f64().unwrap_or_default()),
                ),
                (
                    "Freed",
                    bytes(totals["freedBytes"].as_f64().unwrap_or_default()),
                ),
                ("Captured events", text(&a["capturedEvents"])),
                ("Dropped events", text(&a["droppedEvents"])),
                ("Sampling", format!("1 in {}", text(&a["sampleEvery"]))),
            ]))
            .child(snaps)
            .child(table)
    }
    pub fn memory(&self, cx: &Context<Self>) -> Div {
        if self.heap.open {
            return self.heap_panel(cx);
        }
        let t = self.theme;
        let m = self.tools.get("mem");
        let a = self.tools.get("allocations");
        let live = a["recording"] == true;
        let supported = m["supported"] != false && !m.is_null();
        let mut bar = self
            .toolbar()
            .child(self.memory_tabs(cx))
            .child(self.divider())
            .child(self.tip(
                self.icon_button(Icon::Refresh, "Refresh", Action::Refresh, cx),
                "Refresh",
            ));
        if supported {
            bar = bar.child(self.tip(
                self.labeled(
                    Icon::Gc,
                    "Collect garbage",
                    Action::Send(json!({"cmd":"mem","gc":true,"regions":true})),
                    cx,
                ),
                if self.mini_aot() {
                    "Run a full collection and report before and after"
                } else {
                    "Run two full collections and report before and after"
                },
            ))
        }
        if a["available"] != false {
            bar = bar
                .child(self.divider())
                .child(
                    self.labeled(
                        if live { Icon::Stop } else { Icon::Record },
                        if live {
                            "Stop allocations"
                        } else {
                            "Record allocations"
                        },
                        request("allocations", if live { "stop" } else { "start" }),
                        cx,
                    )
                    .text_color(t.error),
                )
                .when(a["session"].as_f64().unwrap_or_default() > 0., |b| {
                    b.child(self.labeled(
                        Icon::Camera,
                        "Take snapshot",
                        request("allocations", "snapshot"),
                        cx,
                    ))
                })
        }
        if let Some(ms) = m["collectMs"].as_f64() {
            bar = bar.child(div().flex_1()).child(
                div()
                    .text_color(t.subtle)
                    .child(format!("Collected in {ms:.0} ms")),
            );
        }
        let mut body = column().px_4().pb_6().max_w(px(1180.));
        if m.is_null() {
            body = body.child(self.empty(
                Icon::Memory,
                "Loading memory report",
                "Reading the process, heap and GPU figures.",
            ));
        } else if !supported {
            body = body.child(self.empty(
                Icon::Memory,
                "Memory figures are not available",
                &format!("{} The live charts in the Performance monitor still show resident memory where the platform reports it.", text(&m["reason"])),
            ));
        } else {
            let b = &m["breakdown"];
            let p = &m["process"];
            let working = mb(&p["workingSetMB"])
                .or(mb(&p["residentMB"]))
                .or(b["workingSetBytes"].as_f64());
            let js = mb(&m["jsc"]["heapSizeMB"]);
            let rust = mb(&m["rustHeap"]["liveMB"]);
            let gpu = b["gpu"]["dedicatedBytes"].as_f64().filter(|v| *v > 0.);
            body = body
                .child(
                    row()
                        .pt_4()
                        .gap_3()
                        .flex_wrap()
                        .child(
                            self.card(
                                "Total",
                                b["totalBytes"].as_f64(),
                                b["totalLabel"]
                                    .as_str()
                                    .map_or_else(|| text(&b["basis"]), str::to_owned),
                                t.series[0],
                            ),
                        )
                        .child(
                            self.card(
                                "Working set",
                                working,
                                mb(&p["peakWorkingSetMB"])
                                    .or(mb(&p["residentPeakMB"]))
                                    .map_or("Resident pages".into(), |v| {
                                        format!("Peak {}", bytes(v))
                                    }),
                                t.series[1],
                            ),
                        )
                        .child(
                            self.card(
                                "JS heap",
                                js,
                                mb(&m["jsc"]["heapCapacityMB"])
                                    .map_or(String::new(), |v| format!("of {} capacity", bytes(v))),
                                t.series[3],
                            ),
                        )
                        .child(
                            self.card(
                                "Rust heap",
                                rust,
                                mb(&m["rustHeap"]["peakMB"])
                                    .map_or(String::new(), |v| format!("Peak {}", bytes(v))),
                                t.series[2],
                            ),
                        )
                        .child(
                            self.card(
                                "GPU memory",
                                gpu,
                                b["gpu"]["sharedBytes"]
                                    .as_f64()
                                    .map_or("Dedicated".into(), |v| {
                                        format!("Dedicated · {} shared", bytes(v))
                                    }),
                                t.series[4],
                            ),
                        ),
                )
                .child(self.section("Breakdown", b["basis"].as_str().map(str::to_owned)))
                .child(self.regions(m, cx))
                .child(
                    self.section(
                        "JavaScript heap",
                        self.mini_aot()
                            .then(|| "Mini AOT estimates include cells and extra memory.".into()),
                    ),
                )
                .child(self.js_heap(m));
            let addr = &m["addressSpace"];
            if addr.is_object() {
                body = body.child(self.section("Address space", None)).child(
                    self.kv_grid(
                        [
                            ("Private committed", mb(&addr["privateCommittedMB"])),
                            ("Executable", mb(&addr["privateExecutableMB"])),
                            ("Mapped", mb(&addr["mappedCommittedMB"])),
                            ("Images", mb(&addr["imageCommittedMB"])),
                            ("Reserved", mb(&addr["reservedMB"])),
                            ("Virtual", mb(&addr["virtualMB"])),
                            ("Resident", mb(&addr["residentMB"])),
                        ]
                        .into_iter()
                        .filter_map(|(k, v)| Some((k, bytes(v?))))
                        .chain([
                            ("Threads", text(&addr["threads"])),
                            ("Modules", text(&addr["modules"])),
                        ])
                        .collect(),
                    ),
                );
            }
        }
        body = body
            .child(
                self.section(
                    "Allocations",
                    a["elapsedMs"]
                        .as_f64()
                        .filter(|_| a["session"].as_f64().unwrap_or_default() > 0.)
                        .map(|ms| {
                            format!(
                                "{}{:.1} s sampled",
                                if live { "Recording · " } else { "" },
                                ms / 1000.
                            )
                        }),
                ),
            )
            .child(self.allocations(a, cx));
        fill()
            .child(bar)
            .child(self.scroll("memory", div().child(body)))
    }
}
