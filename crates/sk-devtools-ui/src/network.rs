use super::*;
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
        self.tools.net.rows(&self.model, &self.source)
    }
    pub fn network(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let net = &self.tools.net;
        let rows = self.network_rows();
        let cache = self.tools.get("net_cache");
        let mut toolbar = self.toolbar().id("net-filter").overflow_x_scroll();
        for kind in ["All", "Fetch/XHR", "Images", "WS", "Errors"] {
            toolbar = toolbar.child(
                self.toggle(
                    kind,
                    net.kind == kind || (kind == "All" && net.kind.is_empty()),
                    Action::Filter(kind.into()),
                    cx,
                )
                .rounded_sm(),
            )
        }
        let source = if self.source.is_empty() {
            "All sources"
        } else {
            &self.source
        };
        toolbar = toolbar
            .child(self.button(format!("{source} ▾"), Action::Menu(Menu::Sources), cx))
            .child(div().flex_1())
            .child(self.button("Refresh cache", request("net_cache", "stats"), cx));
        if !cache.is_null() {
            toolbar = toolbar.child(self.button("Clear cache", request("net_cache", "clear"), cx))
        }
        let widths = self.tools.widths;
        let width = widths.iter().sum::<f32>();
        let mut head = row()
            .bg(t.bar)
            .w(px(width))
            .border_b_1()
            .border_color(t.border);
        for (i, key) in COLUMNS.iter().enumerate() {
            let arrow = if net.sort != Some(i) {
                ""
            } else if net.descending {
                " ↓"
            } else {
                " ↑"
            };
            head = head
                .child(
                    self.button(format!("{key}{arrow}"), Action::Sort(i), cx)
                        .w(px(widths[i] - 6.))
                        .justify_start()
                        .overflow_hidden()
                        .text_color(t.muted),
                )
                .child(
                    div()
                        .id(("resize", i))
                        .w(px(6.))
                        .h(t.row)
                        .flex_shrink_0()
                        .border_r_1()
                        .border_color(t.border)
                        .cursor(CursorStyle::ResizeLeftRight)
                        .hover(move |s| s.bg(t.accent))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, _, _| {
                                v.tools.resize = Some((i, f32::from(e.position.x), widths[i]))
                            }),
                        ),
                );
        }
        let start = rows
            .iter()
            .filter_map(|r| r.at)
            .reduce(f64::min)
            .unwrap_or_default();
        let duration = rows
            .iter()
            .map(|r| r.at.unwrap_or(start) - start + r.ms.unwrap_or_default())
            .fold(1., f64::max);
        let mut table = div()
            .id("net-table")
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .child(head);
        for r in &rows {
            let seq = r.seq as u64;
            let selected = self.tools.detail == Some(seq);
            let error = r.error.is_some() || r.status.is_some_and(|s| s >= 400.);
            let mut line = row()
                .w(px(width))
                .id(("request", seq))
                .h(px(27.))
                .border_b_1()
                .border_color(t.border)
                .cursor_pointer()
                .hover(move |s| s.bg(t.selection))
                .when(selected, |s| s.bg(t.selection))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.send_tool(json!({"cmd":"net_detail","seq":seq}));
                    cx.notify()
                }));
            let name = if self.source.is_empty() && client::source(r) != "main" {
                format!("[{}] {}", client::source(r), client::name(r))
            } else {
                client::name(r).to_string()
            };
            let cells = [
                name,
                r.status.map_or_else(
                    || if error { "Failed".into() } else { "—".into() },
                    |s| s.to_string(),
                ),
                r.method.clone().unwrap_or_default(),
                r.kind.clone(),
                if r.received.is_some() || client::bytes(r) > 0. {
                    bytes(client::bytes(r))
                } else {
                    "—".into()
                },
                r.ms.map_or("—".into(), |ms| format!("{ms:.1} ms")),
            ];
            for (i, value) in cells.into_iter().enumerate() {
                line = line.child(
                    div()
                        .flex_shrink_0()
                        .w(px(widths[i]))
                        .px_2()
                        .truncate()
                        .text_color(if error {
                            t.error
                        } else if i == 0 {
                            t.accent
                        } else {
                            t.text
                        })
                        .child(value),
                )
            }
            let scale = (widths[6] - 16.) / duration as f32;
            table = table.child(
                line.child(
                    div()
                        .ml(px(8. + (r.at.unwrap_or(start) - start) as f32 * scale))
                        .h(px(8.))
                        .w(px((r.ms.unwrap_or_default() as f32 * scale).max(3.)))
                        .rounded_sm()
                        .bg(if error {
                            t.error
                        } else {
                            t.accent.opacity(0.7)
                        }),
                ),
            )
        }
        if rows.is_empty() {
            table = table
                .child(self.note("No matching requests. Load a resource or change the filters."))
        }
        let mut panel = fill().child(toolbar).child(table);
        if self.tools.detail.is_some() {
            panel = panel.child(self.network_detail(cx))
        }
        let summary = if cache.is_null() {
            "No disk cache".into()
        } else {
            format!(
                "Cache   {} entries   ·   {} / {} MB   ·   {} hits   ·   {} misses",
                text(&cache["entries"]),
                text(&cache["MB"]),
                text(&cache["maxMB"]),
                text(&cache["hits"]),
                text(&cache["misses"])
            )
        };
        panel.child(
            self.toolbar()
                .text_color(t.muted)
                .child(format!(
                    "{} requests   ·   {} received",
                    rows.len(),
                    bytes(rows.iter().map(|r| client::bytes(r)).sum())
                ))
                .child(div().flex_1())
                .child(summary),
        )
    }
    fn network_detail(&self, cx: &Context<Self>) -> Div {
        let d = self.tools.get("net_detail");
        let mut tabs = self.toolbar();
        for (i, label) in NET_TABS.iter().enumerate() {
            tabs = tabs.child(self.toggle(label, i == self.tools.tab, Action::NetTab(i), cx))
        }
        tabs = tabs
            .child(div().flex_1())
            .when(!d.is_null(), |r| {
                r.child(self.button("Copy as cURL", Action::CopyCurl, cx))
            })
            .child(self.button("×", Action::Escape, cx));
        let mut body = div()
            .id("net-detail")
            .flex_1()
            .overflow_scroll()
            .child(self.pair("URL", text(&d["entry"]["url"])));
        if let Some(note) = d["note"].as_str() {
            body = body.child(self.note(note.to_owned()))
        }
        match self.tools.tab {
            0 => {
                for (k, title) in [
                    ("request", "Request headers"),
                    ("response", "Response headers"),
                ] {
                    body = body.child(self.heading(title));
                    if array(&d[k]["headers"]).is_empty() {
                        body = body.child(self.note("No headers captured."));
                    }
                    for h in array(&d[k]["headers"]) {
                        body = body.child(self.pair(text(&h[0]), text(&h[1])))
                    }
                }
            }
            1 => {
                for group in ["timing", "transport"] {
                    body = body.child(self.heading(group));
                    for (key, v) in d[group].as_object().into_iter().flatten() {
                        body = body.child(self.pair(key.clone(), text(v)))
                    }
                }
            }
            tab => {
                body = body.child(self.body(
                    &d[if tab == 2 { "request" } else { "response" }]["body"],
                    cx,
                ))
            }
        }
        column()
            .h(relative(0.51))
            .flex_shrink_0()
            .border_t_1()
            .border_color(self.theme.border)
            .child(tabs)
            .child(body)
    }
    fn body(&self, body: &Value, cx: &Context<Self>) -> Div {
        let Some(data) = body["data"].as_str() else {
            return self.note(if body["evicted"] == true {
                "Body evicted. Repeat the request."
            } else {
                "No captured body. Refresh the request after it completes."
            });
        };
        let raw = if body["encoding"] == "base64" {
            STANDARD.decode(data).unwrap_or_default()
        } else {
            data.as_bytes().to_vec()
        };
        let mut bar = row();
        for (i, label) in ["Preview", "Text", "Hex"].iter().enumerate() {
            bar = bar.child(self.toggle(label, self.tools.format == i, Action::Format(i), cx))
        }
        if body["truncated"] == true {
            bar = bar.child("Capture truncated")
        }
        let out = div().p_2().font_family(self.theme.mono).child(bar);
        if self.tools.format == 0 {
            if let Ok(value) = serde_json::from_slice::<Value>(&raw) {
                return out.child(self.object(
                    format!("net/{:?}/{}", self.tools.detail, self.tools.tab),
                    "",
                    &value,
                    cx,
                ));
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
            out.child(hex)
        } else {
            out.child(String::from_utf8_lossy(&raw).into_owned())
        }
    }
}
