use super::*;
use crate::traffic::FRAMES;
use base64::{engine::general_purpose::STANDARD, Engine};
use sk_devtools_client as client;
use sk_devtools_proto::network::Row;

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
pub(super) fn curl(detail: &Value) -> String {
    let entry = &detail["entry"];
    let mut s = format!(
        "curl -X {} --url {}",
        quote(entry["method"].as_str().unwrap_or("GET")),
        quote(&text(&entry["url"]))
    );
    for header in array(&detail["request"]["headers"]) {
        let kv = format!("{}: {}", text(&header[0]), text(&header[1]));
        s.push_str(&format!(" -H {}", quote(&kv)))
    }
    let body = &detail["request"]["body"];
    if let Some(data) = body["data"].as_str() {
        if body["encoding"] == "base64" {
            return format!(
                "printf %s {} | base64 -d | {s} --data-binary @-",
                quote(data)
            );
        }
        s.push_str(&format!(" --data-raw {}", quote(data)))
    }
    s
}
impl Inspector {
    pub fn network_rows(&self) -> Vec<&Row> {
        self.tools.net.rows(self.net_model(), &self.source)
    }
    pub fn network(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let net = &self.tools.net;
        let rows = self.network_rows();
        let cache = self.tools.get("net_cache");
        let mut toolbar = self
            .toolbar()
            .id("net-filter")
            .overflow_x_scroll()
            .track_scroll(&self.scrolls.get("net-filter"));
        for kind in ["All", "Fetch/XHR", "Images", "WS", "Errors"] {
            toolbar = toolbar.child(self.chip(
                kind,
                net.kind == kind || (kind == "All" && net.kind.is_empty()),
                Action::Filter(kind.into()),
                cx,
            ))
        }
        let source = if self.source.is_empty() {
            "All sources"
        } else {
            &self.source
        };
        toolbar = toolbar
            .when(self.several_sources() || !self.source.is_empty(), |b| {
                b.child(self.divider()).child(self.dropdown(
                    source,
                    Action::Menu(Menu::Sources),
                    cx,
                ))
            })
            .when(!self.archived(), |b| {
                b.child(self.divider()).child(self.conditions_bar(cx))
            })
            .child(div().flex_1())
            .child(self.dropdown("HAR", Action::Net(NetOp::Archives), cx))
            .when(!self.archived(), |b| {
                b.child(self.tip(
                    self.icon_button(
                        Icon::Refresh,
                        "Refresh cache figures",
                        request("net_cache", "stats"),
                        cx,
                    ),
                    "Refresh cache figures",
                ))
            });
        if !cache.is_null() && !self.archived() {
            toolbar = toolbar.child(self.tip(
                self.icon_button(
                    Icon::Trash,
                    "Clear the HTTP cache",
                    request("net_cache", "clear"),
                    cx,
                ),
                "Clear the HTTP cache",
            ))
        }
        let widths = self.tools.widths;
        let width = widths.iter().sum::<f32>();
        let start = rows
            .iter()
            .filter_map(|r| r.at)
            .reduce(f64::min)
            .unwrap_or_default();
        let end = rows
            .iter()
            .map(|r| r.at.unwrap_or(start) + r.ms.unwrap_or_default())
            .fold(start, f64::max);
        let duration = crate::timeline::nice((end - start).max(1.) * 1.05);
        let lane = widths[6] - 16.;
        let scale = lane / duration as f32;
        let step = duration / 4.;
        let ticks: Vec<f64> = (0..=4).map(|i| i as f64 * step).collect();
        let mut head = row()
            .h(px(26.))
            .bg(t.bar)
            .w(px(width))
            .border_b_1()
            .border_color(t.border)
            .text_size(px(11.));
        for (i, key) in COLUMNS.iter().enumerate() {
            let sorted = net.sort == Some(i);
            let mut cell = self
                .clickable(
                    SharedString::from(format!("net-col-{key}")),
                    Action::Sort(i),
                    cx,
                )
                .aria_label(*key)
                .h_full()
                .w(px(widths[i] - 4.))
                .px_2()
                .gap_1()
                .rounded(px(0.))
                .overflow_hidden()
                .text_color(if sorted { t.text } else { t.muted })
                .when((4..6).contains(&i), |c| c.justify_end());
            if i == 6 {
                cell = cell.relative().children(ticks.iter().skip(1).map(|v| {
                    div()
                        .absolute()
                        .top(px(5.))
                        .left(px(8. + *v as f32 * scale - 40.))
                        .w(px(36.))
                        .text_right()
                        .text_size(px(10.))
                        .text_color(t.subtle)
                        .child(crate::timeline::ms(*v))
                }));
                cell = cell.child(div().child(if sorted { "Waterfall" } else { "" }));
            } else {
                cell = cell.child(*key);
            }
            if sorted {
                cell = cell.child(
                    icon(if net.descending {
                        Icon::ArrowDown
                    } else {
                        Icon::ArrowUp
                    })
                    .size(px(12.))
                    .text_color(t.accent),
                );
            }
            head = head.child(cell).child(
                div()
                    .id(("resize", i))
                    .w(px(4.))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .child(div().w(px(1.)).h(px(14.)).mt(px(6.)).bg(t.border))
                    .hover(move |s| s.bg(t.focus.opacity(0.4)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, _| {
                            v.tools.resize = Some((i, f32::from(e.position.x), widths[i]))
                        }),
                    ),
            );
        }
        let mut table = div().child(head);
        let left = widths[..6].iter().sum::<f32>();
        for r in &rows {
            let seq = r.seq as u64;
            let selected = self.tools.detail == Some(seq);
            let menu = self.request_menu(&r.url);
            let failed = r.error.is_some() || r.status.is_some_and(|s| s >= 400.);
            let mut line = row()
                .w(px(width))
                .id(("request", seq))
                .relative()
                .h(px(24.))
                .border_b_1()
                .border_color(t.border.opacity(0.6))
                .cursor_pointer()
                .when(!selected, |s| s.hover(move |s| s.bg(t.hover)))
                .when(selected, |s| s.bg(t.selected))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.send_tool(json!({"cmd":"net_detail","seq":seq}));
                    cx.notify()
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                        v.mouse = (f32::from(e.position.x), f32::from(e.position.y));
                        v.act(Action::RowMenu(menu.clone()), w, cx)
                    }),
                );
            for v in ticks.iter().skip(1) {
                line = line.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(left + 8. + *v as f32 * scale))
                        .w(px(1.))
                        .bg(t.border.opacity(0.5)),
                );
            }
            let src = client::source(r);
            let status = r.status.map_or_else(
                || {
                    if failed {
                        "Failed".into()
                    } else {
                        "Pending".into()
                    }
                },
                |s| format!("{s:.0}"),
            );
            let size = if r.received.is_some() || client::bytes(r) > 0. {
                bytes(client::bytes(r))
            } else {
                "—".into()
            };
            let time = r.ms.map_or("—".into(), crate::timeline::ms);
            line = line
                .child(
                    row()
                        .w(px(widths[0]))
                        .flex_none()
                        .px_2()
                        .gap_2()
                        .overflow_hidden()
                        .child(
                            icon(match r.kind.as_str() {
                                "ws" => Icon::Globe,
                                "img" => Icon::File,
                                _ => Icon::File,
                            })
                            .size(px(14.))
                            .text_color(if failed {
                                t.error
                            } else {
                                t.subtle
                            }),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_color(if failed { t.error } else { t.text })
                                .child(self.selectable(client::name(r).to_string()).on_button()),
                        )
                        .when(self.source.is_empty() && src != "main", |c| {
                            c.child(self.badge(src.to_owned(), t.muted))
                        }),
                )
                .child(
                    div()
                        .w(px(widths[1]))
                        .flex_none()
                        .px_2()
                        .truncate()
                        .text_color(if failed {
                            t.error
                        } else if r.status.is_some_and(|s| s >= 300.) {
                            t.warn
                        } else {
                            t.text
                        })
                        .child(self.selectable(status).on_button()),
                )
                .child(
                    div()
                        .w(px(widths[2]))
                        .flex_none()
                        .px_2()
                        .truncate()
                        .text_color(t.muted)
                        .child(
                            self.selectable(r.method.clone().unwrap_or_default())
                                .on_button(),
                        ),
                )
                .child(
                    div()
                        .w(px(widths[3]))
                        .flex_none()
                        .px_2()
                        .truncate()
                        .text_color(t.muted)
                        .child(self.selectable(r.kind.clone()).on_button()),
                )
                .child(
                    div()
                        .w(px(widths[4]))
                        .flex_none()
                        .px_2()
                        .text_right()
                        .truncate()
                        .font_family(t.mono)
                        .text_size(px(11.))
                        .child(self.selectable(size).on_button()),
                )
                .child(
                    div()
                        .w(px(widths[5]))
                        .flex_none()
                        .px_2()
                        .text_right()
                        .truncate()
                        .font_family(t.mono)
                        .text_size(px(11.))
                        .child(self.selectable(time).on_button()),
                )
                .child(
                    div()
                        .ml(px(8. + (r.at.unwrap_or(start) - start) as f32 * scale))
                        .h(px(10.))
                        .w(px((r.ms.unwrap_or_default() as f32 * scale).max(2.)))
                        .rounded(px(2.))
                        .bg(if failed {
                            t.error
                        } else if r.ms.is_none() {
                            t.subtle
                        } else {
                            t.accent
                        }),
                );
            table = table.child(line)
        }
        let mut panel = fill().child(toolbar).children(self.traffic_bars(cx));
        if self.mini_aot() && net.kind == "WS" && !self.archived() {
            panel = panel.child(self.empty(
                Icon::Message,
                "WebSocket recording is unavailable",
                sk_devtools_proto::MINI_NO_WS,
            ))
        } else if rows.is_empty() {
            panel = panel.child(self.empty(
                Icon::Globe,
                if self.net_model().requests.is_empty() {
                    "No requests yet"
                } else {
                    "No requests match"
                },
                if self.net_model().requests.is_empty() {
                    "Requests the app makes appear here as they start."
                } else {
                    "Change the type filter, the source or the URL filter."
                },
            ))
        } else {
            panel = panel.child(self.scroll("net-table", table))
        }
        if self.tools.detail.is_some() {
            panel = panel.child(self.network_detail(cx))
        }
        let summary: String = if self.archived() {
            String::new()
        } else if cache.is_null() {
            "No disk cache".into()
        } else {
            format!(
                "Cache {} entries · {} of {} MB · {} hits · {} misses",
                text(&cache["entries"]),
                text(&cache["MB"]),
                text(&cache["maxMB"]),
                text(&cache["hits"]),
                text(&cache["misses"])
            )
        };
        panel.child(
            row()
                .h(px(24.))
                .flex_none()
                .px_3()
                .gap_4()
                .bg(t.bar)
                .border_t_1()
                .border_color(t.border)
                .text_size(px(11.))
                .text_color(t.muted)
                .child(self.selectable(format!(
                    "{} {}",
                    rows.len(),
                    if rows.len() == 1 {
                        "request"
                    } else {
                        "requests"
                    }
                )))
                .child(self.selectable(format!(
                    "{} transferred",
                    bytes(rows.iter().map(|r| client::bytes(r)).sum())
                )))
                .when(end > start, |r| {
                    r.child(
                        self.selectable(format!(
                            "Finished in {}",
                            crate::timeline::ms(end - start)
                        )),
                    )
                })
                .child(div().flex_1())
                .child(self.selectable(summary)),
        )
    }
    fn header_list(&self, title: &str, headers: &[Value]) -> Div {
        let t = self.theme;
        let mut out = column().child(self.heading(title.to_owned()));
        if headers.is_empty() {
            return out.child(
                row()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .text_color(t.muted)
                    .child(icon(Icon::Info).size(px(14.)).text_color(t.subtle))
                    .child(format!(
                        "No {} were captured for this request.",
                        title.to_lowercase()
                    )),
            );
        }
        for h in headers {
            out = out.child(
                row()
                    .items_start()
                    .min_h(px(24.))
                    .px_3()
                    .py(px(3.))
                    .gap_3()
                    .border_b_1()
                    .border_color(t.border.opacity(0.6))
                    .child(
                        div()
                            .w(px(176.))
                            .flex_shrink_0()
                            .truncate()
                            .text_color(t.muted)
                            .child(self.selectable(text(&h[0]))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(t.text)
                            .child(self.selectable(text(&h[1]))),
                    ),
            )
        }
        out
    }
    fn network_detail(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let d = self.tools.get("net_detail");
        let mut tabs = row().h_full();
        let shown = self.net_tabs();
        for (i, label) in shown.iter().map(|i| (*i, NET_TABS[*i])) {
            let selected = i == self.tools.tab;
            tabs = tabs.child(
                self.clickable(
                    SharedString::from(format!("net-tab-{label}")),
                    Action::NetTab(i),
                    cx,
                )
                .aria_label(label)
                .role(Role::Tab)
                .aria_selected(selected)
                .relative()
                .h_full()
                .px_3()
                .rounded(px(0.))
                .text_color(if selected { t.text } else { t.muted })
                .child(label)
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
        let bar = row()
            .h(px(32.))
            .flex_none()
            .pr_2()
            .gap_1()
            .bg(t.bar)
            .border_b_1()
            .border_color(t.border)
            .child(tabs)
            .child(div().flex_1())
            .when(!d.is_null() && !shown.contains(&FRAMES), |r| {
                r.child(self.labeled(Icon::Copy, "Copy as cURL", Action::CopyCurl, cx))
            })
            .child(self.tip(
                self.icon_button(Icon::Close, "Close details", Action::Escape, cx),
                "Close details",
            ));
        let entry = &d["entry"];
        let mut body = div();
        if d.is_null() {
            body = body.child(self.note("Loading request details…"));
        } else {
            if let Some(note) = d["note"].as_str() {
                body = body.child(
                    row()
                        .px_3()
                        .py_2()
                        .gap_2()
                        .bg(t.warn.opacity(0.08))
                        .text_color(t.warn)
                        .child(icon(Icon::Info).size(px(14.)))
                        .child(self.selectable(note.to_owned())),
                )
            }
            match self.tools.tab {
                0 => {
                    body = body
                        .child(self.heading("General"))
                        .child(self.pair("Request URL", text(&entry["url"])))
                        .child(self.pair(
                            "Request method",
                            entry["method"].as_str().unwrap_or("GET").to_owned(),
                        ))
                        .child(
                            self.pair(
                                "Status code",
                                entry["status"]
                                    .as_f64()
                                    .map_or_else(|| text(&entry["error"]), |s| format!("{s:.0}")),
                            ),
                        )
                        .child(self.pair("Type", text(&entry["kind"])));
                    body = if entry["kind"] == "ws" {
                        body.child(self.socket_summary(&d["ws"]))
                    } else {
                        body.child(
                            self.header_list("Response headers", array(&d["response"]["headers"])),
                        )
                        .child(self.header_list("Request headers", array(&d["request"]["headers"])))
                    };
                }
                1 => {
                    for (group, title) in [("timing", "Timing"), ("transport", "Transport")] {
                        let fields = d[group].as_object();
                        body = body.child(self.heading(title));
                        if fields.is_none_or(|f| f.is_empty()) {
                            body = body.child(self.note(format!(
                                "No {} figures for this request.",
                                title.to_lowercase()
                            )));
                        }
                        let peak = fields
                            .into_iter()
                            .flatten()
                            .filter_map(|(_, v)| v.as_f64())
                            .fold(1e-9, f64::max);
                        for (key, v) in fields.into_iter().flatten() {
                            body = body.child(
                                row()
                                    .h(px(24.))
                                    .px_3()
                                    .gap_3()
                                    .child(
                                        div()
                                            .w(px(176.))
                                            .flex_none()
                                            .text_color(t.muted)
                                            .child(self.selectable(key.clone())),
                                    )
                                    .when_some(v.as_f64().filter(|_| group == "timing"), |r, n| {
                                        r.child(
                                            div()
                                                .w(px(160.))
                                                .h(px(6.))
                                                .rounded(px(3.))
                                                .bg(t.hover)
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .rounded(px(3.))
                                                        .w(relative((n / peak) as f32))
                                                        .bg(t.accent),
                                                ),
                                        )
                                    })
                                    .child(
                                        div()
                                            .font_family(t.mono)
                                            .text_size(px(11.))
                                            .child(self.selectable(text(v))),
                                    ),
                            )
                        }
                    }
                }
                FRAMES => {}
                tab => {
                    body = body.child(self.body(
                        &d[if tab == 2 { "request" } else { "response" }]["body"],
                        format!("{:?}/{tab}", self.tools.detail),
                        cx,
                    ))
                }
            }
        }
        let pane = column()
            .h(relative(0.5))
            .flex_shrink_0()
            .border_t_1()
            .border_color(t.strong)
            .child(bar);
        if self.tools.tab == FRAMES && !d.is_null() {
            return pane.child(self.frames_pane(cx));
        }
        pane.child(self.scroll_item(
            format!("net-detail-{}", NET_TABS[self.tools.tab]),
            &format!("{:?}", self.tools.detail),
            body,
        ))
    }
    /// `id` names the body, for what is unfolded in it.
    pub fn body(&self, body: &Value, id: String, cx: &Context<Self>) -> Div {
        let Some(data) = body["data"].as_str() else {
            return self.empty(
                Icon::Inbox,
                if body["evicted"] == true {
                    "Body evicted"
                } else {
                    "No body captured"
                },
                if body["evicted"] == true {
                    "The capture buffer dropped this body. Repeat the request to see it."
                } else {
                    "This request has no captured body yet. Open it again after it completes."
                },
            );
        };
        let raw = if body["encoding"] == "base64" {
            STANDARD.decode(data).unwrap_or_default()
        } else {
            data.as_bytes().to_vec()
        };
        let mut bar = row().gap_1().pb_2();
        for (i, label) in ["Preview", "Text", "Hex"].iter().enumerate() {
            bar = bar.child(self.chip(label, self.tools.format == i, Action::Format(i), cx))
        }
        if body["truncated"] == true {
            bar = bar.child(self.badge("Capture truncated", self.theme.warn))
        }
        let out = div()
            .p_3()
            .font_family(self.theme.mono)
            .child(bar.font_family(self.theme.ui));
        if self.tools.format == 0 {
            if let Ok(value) = serde_json::from_slice::<Value>(&raw) {
                return out.child(self.object(format!("net/{id}"), "", &value, cx));
            }
            let format = match image::guess_format(&raw) {
                Ok(image::ImageFormat::Png) => Some(gpui::ImageFormat::Png),
                Ok(image::ImageFormat::Jpeg) => Some(gpui::ImageFormat::Jpeg),
                Ok(image::ImageFormat::Gif) => Some(gpui::ImageFormat::Gif),
                Ok(image::ImageFormat::WebP) => Some(gpui::ImageFormat::Webp),
                _ => None,
            };
            if let Some(format) = format {
                return out.child(
                    gpui::img(std::sync::Arc::new(gpui::Image::from_bytes(format, raw)))
                        .w(px(360.))
                        .h(px(180.))
                        .object_fit(gpui::ObjectFit::Contain),
                );
            }
        }
        if self.tools.format == 2 || (self.tools.format == 0 && std::str::from_utf8(&raw).is_err())
        {
            let hex = raw
                .chunks(16)
                .enumerate()
                .map(|(i, line)| {
                    format!(
                        "{:06x}   {}",
                        i * 16,
                        line.iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            out.child(self.selectable(hex))
        } else {
            out.child(self.selectable(String::from_utf8_lossy(&raw).into_owned()))
        }
    }
}
