use super::*;
use sk_devtools_client::{flame, series};

impl Inspector {
    pub fn performance(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let status = self.tools.get("trace");
        let live = status["recording"] == true;
        let mut bar = self.toolbar().child(
            self.button(
                if live { "■  Stop" } else { "●  Record" },
                request(
                    "trace",
                    if live {
                        "recording-stop"
                    } else {
                        "recording-start"
                    },
                ),
                cx,
            )
            .text_color(t.error),
        );
        if live {
            bar = bar.child(self.button(
                "Add marker",
                Action::Prompt(
                    "Marker label",
                    json!({"cmd":"trace","op":"mark"}),
                    "Checkpoint".into(),
                ),
                cx,
            ))
        }
        let frames = self.tools.get("frames");
        if !live && count(&frames["total"]) > FRAME_PAGE {
            let at = count(&frames["offset"]);
            if at > 0 {
                bar = bar.child(self.button(
                    "Earlier frames",
                    Action::Send(frame_page(at.saturating_sub(FRAME_PAGE))),
                    cx,
                ));
            }
            if let Some(next) = frames["nextOffset"].as_u64() {
                bar = bar.child(self.button("Later frames", Action::Send(frame_page(next)), cx));
            }
        }
        let mut charts = row().gap_3().p_3();
        for (label, key, unit, color) in [
            ("Frame", "avgMs", "ms", t.accent),
            ("FPS", "fps", "fps", t.value),
            ("CPU work · p50", "workP50Ms", "ms", t.tag),
            ("GPU memory", "gpuBytes", "MB", t.warn),
            ("Resident", "residentBytes", "MB", t.accent),
        ] {
            let points = series(&self.model, key);
            let peak = points.iter().copied().fold(1., f64::max);
            let last = points
                .last()
                .map_or_else(|| "Unavailable".into(), |v| format!("{v:.1} {unit}"));
            charts = charts.child(
                column()
                    .flex_1()
                    .gap_1()
                    .child(div().text_color(t.muted).child(label))
                    .child(
                        div()
                            .text_color(color)
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(last),
                    )
                    .child(
                        div().bg(color.opacity(0.06)).child(
                            gpui::canvas(
                                |_, _, _| (),
                                move |bounds, _, w, _| {
                                    let step =
                                        f32::from(bounds.size.width) / points.len().max(1) as f32;
                                    for (i, n) in points.iter().rev().enumerate() {
                                        let h = (f32::from(bounds.size.height)
                                            * (*n / peak) as f32)
                                            .max(1.);
                                        let origin = point(
                                            bounds.right() - px((i + 1) as f32 * step),
                                            bounds.bottom() - px(h),
                                        );
                                        w.paint_quad(gpui::fill(
                                            Bounds::new(origin, size(px(step.max(1.)), px(h))),
                                            color.opacity(0.75),
                                        ));
                                    }
                                },
                            )
                            .w_full()
                            .h(px(64.)),
                        ),
                    ),
            )
        }
        let rows = array(&frames["frames"]);
        let mut out = fill()
            .child(bar.child(div().flex_1()).child(if live {
                "Recording"
            } else {
                "Live overview"
            }))
            .child(charts);
        if rows.is_empty() {
            return out.child(self.heading("Frame timeline")).child(self.note(
                "Record while interacting with the app, then select a frame to inspect its spans.",
            ));
        }
        let max = rows
            .iter()
            .filter_map(|f| f["durationMs"].as_f64())
            .fold(16.67, f64::max);
        let mut timeline = row()
            .id("timeline")
            .items_end()
            .overflow_x_scroll()
            .px_3()
            .h(px(106.));
        let mut markers = row().id("marks").overflow_x_scroll().px_2();
        for f in rows {
            let ms = f["durationMs"].as_f64().unwrap_or_default();
            let id = count(&f["id"]);
            let action =
                Action::Send(json!({"cmd":"trace","op":"frame","frameId":id,"limit":1000}));
            let marks = array(&f["marks"]);
            let color = if self.tools.frame == Some(id) {
                t.tag
            } else if ms > 16.67 {
                t.warn
            } else {
                t.accent
            };
            let bar = self
                .button("", action.clone(), cx)
                .px_0()
                .mr(px(2.))
                .w(px(10.))
                .h(px((ms / max * 82.) as f32 + 4.))
                .bg(color.opacity(0.77))
                .when(!marks.is_empty(), |r| r.border_t_4().border_color(t.error));
            timeline = timeline.child(self.tip(bar, format!("Frame {id} · {ms:.2} ms")));
            for mark in marks {
                markers = markers.child(
                    self.button(format!("◆ {} · {id}", text(mark)), action.clone(), cx)
                        .text_color(t.warn),
                )
            }
        }
        out = out
            .child(self.heading(format!(
                "Frame timeline    ·    {} frames    ·    {:.1} ms peak",
                text(&frames["total"]),
                max
            )))
            .child(timeline)
            .child(markers);
        let detail = self.tools.get("frame");
        if detail.is_null() {
            return out.child(self.note("Select a bar to see the flame chart."));
        }
        let spans = flame(detail);
        let height = (spans.iter().map(|s| s.depth).max().unwrap_or_default() + 1) as f32 * 26.;
        let mut plot = div().relative().h(px(height)).w_full().min_w(px(940.));
        for (i, s) in spans.iter().enumerate() {
            let color = [t.accent, t.value, t.tag, t.warn][s.depth % 4];
            let label = format!("{}  {:.2} ms", s.label, s.ms);
            plot = plot.child(
                div()
                    .id(("flame-span", i))
                    .child(
                        self.tip(
                            self.button(
                                if s.width > 0.042 {
                                    label.clone()
                                } else {
                                    String::new()
                                },
                                Action::CopyText(label.clone()),
                                cx,
                            ),
                            label,
                        )
                        .w_full()
                        .overflow_hidden()
                        .justify_start()
                        .px_0()
                        .text_color(color)
                        .bg(color.opacity(0.35))
                        .border_r_1()
                        .border_color(t.surface),
                    )
                    .absolute()
                    .left(relative(s.left))
                    .top(px(26. * s.depth as f32))
                    .w(relative(s.width))
                    .min_w(px(2.)),
            )
        }
        let mut ranked = spans.iter().collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.ms.total_cmp(&a.ms));
        out.child(self.heading(format!(
            "Frame {}    ·    {} ms    ·    {} spans",
            text(&detail["frame"]["id"]),
            text(&detail["frame"]["durationMs"]),
            text(&detail["total"])
        )))
        .child(
            div()
                .id("flame")
                .flex_1()
                .overflow_scroll()
                .p_3()
                .child(plot)
                .child(self.heading("Longest spans"))
                .children(
                    ranked
                        .iter()
                        .take(12)
                        .map(|s| self.pair(format!("{:.3} ms", s.ms), s.label.to_owned())),
                )
                .children(
                    array(&detail["frame"]["hints"])
                        .iter()
                        .map(|h| self.note(text(&h["message"]))),
                ),
        )
    }
    pub fn memory(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let m = self.tools.get("mem");
        let a = self.tools.get("allocations");
        let live = a["recording"] == true;
        let supported = m["supported"] != false;
        let mut bar = self
            .toolbar()
            .child(self.button("Refresh", Action::Refresh, cx));
        if supported {
            bar = bar.child(self.button(
                "Collect garbage",
                Action::Send(json!({"cmd":"mem","gc":true,"regions":true})),
                cx,
            ))
        }
        if a["available"] != false {
            bar = bar
                .child(div().flex_1())
                .child(
                    self.button(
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
                .child(self.button("Snapshot", request("allocations", "snapshot"), cx))
        }
        let mut left = div()
            .id("regions")
            .flex_1()
            .h_full()
            .overflow_scroll()
            .border_r_1()
            .border_color(t.border);
        if !supported {
            left = left.child(self.note(text(&m["reason"])))
        }
        let resident = series(&self.model, "residentBytes");
        let rss = m["process"]["workingSetMB"]
            .as_f64()
            .or(m["process"]["residentMB"].as_f64())
            .or(resident.last().copied());
        left = left.child(self.heading("Process memory")).child(self.pair(
            "Resident set",
            rss.map_or("Unavailable".into(), |v| format!("{v:.1} MB")),
        ));
        let b = &m["breakdown"];
        let total = b["totalBytes"].as_f64().unwrap_or_default().max(1.);
        if let Some(basis) = b["basis"].as_str() {
            left = left.child(self.heading(format!("Regions · {basis}")))
        }
        for c in array(&b["categories"]) {
            let n = c["bytes"].as_f64().unwrap_or_default();
            left = left.child(self.pair(text(&c["label"]), bytes(n))).child(
                div()
                    .bg(t.accent)
                    .w(relative((n / total).min(1.) as f32))
                    .h(px(3.)),
            )
        }
        for (name, k) in [
            ("Garbage collection", "gc"),
            ("JavaScriptCore", "jsc"),
            ("Regions", "addressSpace"),
            ("GPU", "gpu"),
            ("Rust heap", "rustHeap"),
        ] {
            if !m[k].is_null() {
                left = left.child(
                    self.object(format!("mem/{k}"), name, &m[k], cx)
                        .px_3()
                        .py_1(),
                )
            }
        }
        let mut right = div()
            .id("allocations")
            .flex_1()
            .h_full()
            .overflow_scroll()
            .child(self.heading("Allocation snapshots"));
        if a["available"] == false {
            right = right.child(self.note("Allocation tracking is unavailable in this build."))
        } else if a["session"].as_f64().unwrap_or_default() == 0. {
            right=right.child(self.note("Record allocations during an interaction, then take a snapshot to see live bytes by site."))
        } else {
            right = right
                .child(self.pair("Captured events", text(&a["capturedEvents"])))
                .child(self.pair("Dropped events", text(&a["droppedEvents"])));
            for (name, k) in [
                ("Live", "liveBytes"),
                ("Allocated", "allocatedBytes"),
                ("Freed", "freedBytes"),
            ] {
                right =
                    right.child(self.pair(name, bytes(a["totals"][k].as_f64().unwrap_or_default())))
            }
            for r in array(&a["rows"]) {
                right = right.child(self.pair(
                    bytes(r["liveBytes"].as_f64().unwrap_or_default()),
                    format!("{} · {}", text(&r["category"]), text(&r["site"])),
                ))
            }
        }
        fill()
            .child(bar)
            .child(row().flex_1().min_h_0().child(left).child(right))
    }
}
