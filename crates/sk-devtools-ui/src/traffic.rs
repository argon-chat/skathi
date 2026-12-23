//! What the Network panel does beyond listing requests: throttling, blocking, archives and the
//! messages of a WebSocket.

use super::*;
use crate::logs::clock;
use base64::{engine::general_purpose::STANDARD, Engine};
use sk_devtools_client::Failure;
use sk_devtools_proto::{har, network::PRESETS};

pub const FRAMES: usize = 4;
const FRAMES_AREA: &str = "net-frames";
const FRAMES_KEPT: usize = 2000;
const SHOWN: [&str; 3] = ["All", "Sent", "Received"];
const UNSUPPORTED: &str = "The connected app's version of Skathi does not support this";

#[derive(Clone, Debug)]
pub enum NetOp {
    Throttle,
    Blocking,
    Block(String),
    Unblock(String),
    Archives,
    Export { sensitive: bool },
    Save { path: PathBuf, sensitive: bool },
    Import,
    Load(PathBuf),
    Live,
    Dismiss,
    Frame(u64),
    Show(usize),
}

/// The requests of an HTTP Archive, shown in place of the app's.
pub struct Archive {
    name: String,
    cut: Vec<String>,
    model: Model,
    details: BTreeMap<u64, Value>,
}

#[derive(Default)]
pub struct Traffic {
    archive: Option<Archive>,
    /// Whether the list of blocked URLs is open.
    blocking: bool,
    notice: Option<String>,
    frames: Vec<Value>,
    next: u64,
    dropped: u64,
    asked: bool,
    /// More was announced while an answer was on its way.
    missed: bool,
    frame: Option<u64>,
    shown: usize,
}

impl Traffic {
    /// Forgets the messages of the socket that was open.
    pub fn close(&mut self) {
        self.frames.clear();
        self.next = 0;
        self.dropped = 0;
        self.frame = None;
    }
    pub fn disconnected(&mut self) {
        self.close();
        self.asked = false;
        self.missed = false;
        self.notice = None;
    }
}

/// `://host/` of a URL, a pattern for everything on that host.
fn host_pattern(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next().filter(|h| !h.is_empty())?;
    Some(format!("://{host}/"))
}

fn size_of(v: &Value) -> String {
    bytes(v.as_f64().unwrap_or_default())
}

fn first_line(frame: &Value) -> String {
    let body = &frame["body"];
    let Some(data) = body["data"].as_str() else {
        return "Blob".into();
    };
    if body["encoding"] != "base64" {
        return data
            .chars()
            .take(300)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
    }
    let head = data.get(..32).unwrap_or(data);
    STANDARD
        .decode(head)
        .unwrap_or_default()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

impl Inspector {
    fn supports(&self, feature: &str) -> bool {
        self.target.has(feature)
    }
    pub fn net_model(&self) -> &Model {
        self.traffic
            .archive
            .as_ref()
            .map_or(&self.model, |a| &a.model)
    }
    pub fn archived(&self) -> bool {
        self.traffic.archive.is_some()
    }
    pub fn archived_detail(&self, seq: Option<u64>) -> Option<Value> {
        let archive = self.traffic.archive.as_ref()?;
        Some(archive.details.get(&seq?).cloned().unwrap_or_default())
    }
    fn blocked(&self) -> Vec<String> {
        array(&self.tools.get("net_conditions")["blocked"])
            .iter()
            .map(text)
            .collect()
    }
    fn preset(&self) -> &str {
        self.tools.get("net_conditions")["preset"]
            .as_str()
            .unwrap_or("none")
    }
    /// Whether the app's network is not the one the machine has.
    pub fn conditioned(&self) -> bool {
        self.preset() != "none" || !self.blocked().is_empty()
    }
    fn is_socket(&self) -> bool {
        self.tools.detail.is_some_and(|seq| {
            self.net_model().requests.iter().any(|e| {
                matches!(e, sk_devtools_proto::network::Entry::Row(r)
                    if r.seq as u64 == seq && r.kind == "ws")
            })
        })
    }
    pub fn net_tabs(&self) -> &'static [usize] {
        if self.is_socket() {
            &[0, 1, FRAMES]
        } else {
            &[0, 1, 2, 3]
        }
    }
    pub fn load_traffic(&mut self) {
        if self.supports("net-conditions") {
            self.client.request(json!({"cmd":"net_conditions"}))
        }
    }
    fn set_blocked(&mut self, patterns: Vec<String>) {
        self.send_tool(json!({"cmd":"net_conditions","block":patterns.join(" ")}))
    }

    pub fn net_op(&mut self, op: NetOp, w: &mut Window, cx: &mut Context<Self>) {
        match op {
            NetOp::Throttle => {
                let send = |request: Value| Action::Send(request);
                let set = |id: &str| send(json!({"cmd":"net_conditions","preset":id}));
                let mut items = vec![
                    ("No throttling".to_owned(), set("none")),
                    ("Offline".to_owned(), set("offline")),
                ];
                items.extend(PRESETS.iter().map(|p| {
                    let label = format!(
                        "{} · {} kbit/s, {} ms",
                        p.label,
                        p.download,
                        p.latency.round()
                    );
                    (label, set(p.id))
                }));
                let now = self.tools.get("net_conditions");
                let figure = |key: &str, or: f64| now[key].as_f64().unwrap_or(or).to_string();
                let value = if self.preset() == "none" {
                    "100, 5000, 1000".to_owned()
                } else {
                    [
                        figure("latency", 0.),
                        figure("download", 0.),
                        figure("upload", 0.),
                    ]
                    .join(", ")
                };
                let title = "Latency in ms, then download and upload in kbit/s (0 for no limit)";
                items.push((
                    "Custom…".to_owned(),
                    Action::Prompt(title, json!({"cmd":"net-custom"}), value),
                ));
                self.open_menu(items);
            }
            NetOp::Blocking => self.traffic.blocking = !self.traffic.blocking,
            NetOp::Block(pattern) => {
                let mut patterns = self.blocked();
                patterns.extend(pattern.split_whitespace().map(str::to_owned));
                let mut seen = HashSet::new();
                patterns.retain(|p| seen.insert(p.clone()));
                self.traffic.blocking = true;
                self.set_blocked(patterns)
            }
            NetOp::Unblock(pattern) => {
                let mut patterns = self.blocked();
                patterns.retain(|p| *p != pattern);
                self.set_blocked(patterns)
            }
            NetOp::Archives => {
                let mut items = vec![];
                if self.archived() {
                    items.push(("Back to the app's requests".to_owned(), NetOp::Live));
                } else if self.supports("net-har") {
                    items.push((
                        "Export as HAR…".to_owned(),
                        NetOp::Export { sensitive: false },
                    ));
                    items.push((
                        "Export as HAR with cookies and credentials…".to_owned(),
                        NetOp::Export { sensitive: true },
                    ));
                }
                items.push(("Import HAR…".to_owned(), NetOp::Import));
                let items = items.into_iter().map(|(l, op)| (l, Action::Net(op)));
                self.open_menu(items.collect())
            }
            NetOp::Export { sensitive } => {
                self.show_network(w, cx);
                if !self.supports("net-har") {
                    self.errors[2] = Some(format!("{UNSUPPORTED}."));
                    return;
                }
                let home = std::env::home_dir().unwrap_or_default();
                let asked = cx.prompt_for_new_path(&home, Some("requests.har"));
                cx.spawn_in(w, async move |view, cx| {
                    let Ok(answer) = asked.await else { return };
                    let _ = view.update_in(cx, |v, w, cx| match answer {
                        Ok(Some(path)) => {
                            v.act(Action::Net(NetOp::Save { path, sensitive }), w, cx)
                        }
                        Ok(None) => {}
                        Err(e) => {
                            v.errors[2] = Some(sentence(&e.to_string()));
                            cx.notify()
                        }
                    });
                })
                .detach()
            }
            NetOp::Save {
                mut path,
                sensitive,
            } => {
                if path.extension().is_none() {
                    path.set_extension("har");
                }
                self.traffic.notice = None;
                self.send_tool(json!({"cmd":"net_har","path":path,"sensitive":sensitive}))
            }
            NetOp::Import => {
                self.show_network(w, cx);
                let asked = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Open".into()),
                });
                cx.spawn_in(w, async move |view, cx| {
                    let Ok(answer) = asked.await else { return };
                    let _ = view.update_in(cx, |v, w, cx| match answer {
                        Ok(paths) => {
                            if let Some(path) = paths.and_then(|p| p.into_iter().next()) {
                                v.act(Action::Net(NetOp::Load(path)), w, cx)
                            }
                        }
                        Err(e) => {
                            v.errors[2] = Some(sentence(&e.to_string()));
                            cx.notify()
                        }
                    });
                })
                .detach()
            }
            NetOp::Load(path) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let read =
                    cx.background_spawn(async move { sk_devtools_client::read_archive(&path) });
                cx.spawn(async move |view, cx| {
                    let result = read.await;
                    let _ = view.update(cx, |v, cx| {
                        v.show_archive(name, result);
                        cx.notify()
                    });
                })
                .detach()
            }
            NetOp::Live => {
                self.close_request();
                self.traffic.archive = None;
            }
            NetOp::Dismiss => self.traffic.notice = None,
            NetOp::Frame(n) => {
                self.traffic.frame = (self.traffic.frame != Some(n)).then_some(n);
                self.tools.format = 0;
            }
            NetOp::Show(i) => self.traffic.shown = i,
        }
    }
    fn show_network(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.panel != 2 || self.settings_open {
            self.act(Action::Panel(2), w, cx)
        }
    }
    fn close_request(&mut self) {
        self.tools.detail = None;
        self.tools.data.remove("net_detail");
        self.tools.tab = 0;
        self.traffic.close();
    }
    pub fn show_archive(&mut self, name: String, result: Result<har::Archive, String>) {
        match result {
            Ok(har::Archive { rows, details, cut }) => {
                self.close_request();
                self.errors[2] = None;
                self.traffic.notice = None;
                self.source.clear();
                self.tools.net.kind.clear();
                self.traffic.archive = Some(Archive {
                    name,
                    cut,
                    model: Model {
                        requests: rows.into(),
                        ..Default::default()
                    },
                    details,
                })
            }
            Err(e) => self.errors[2] = Some(sentence(&format!("cannot open {name}: {e}"))),
        }
    }
    /// The answers a prompt of this file gives.
    pub fn net_prompt(&mut self, cmd: &str, text: String, w: &mut Window, cx: &mut Context<Self>) {
        if cmd == "net-block" {
            return self.net_op(NetOp::Block(text), w, cx);
        }
        let figures: Vec<f64> = text
            .split([',', ' ', '/', ';'])
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        match figures[..] {
            [latency, download, upload] => self.send_tool(json!({
                "cmd":"net_conditions","offline":false,
                "latency":latency,"download":download,"upload":upload,
            })),
            _ => self.errors[2] = Some(
                "Enter three numbers: latency, download and upload, for example 100, 5000, 1000."
                    .into(),
            ),
        }
    }

    pub fn har_reply(&mut self, req: &Value, data: &Value) {
        let n = data["entries"].as_u64().unwrap_or_default();
        let s = if n == 1 { "" } else { "s" };
        let omitted = if req["sensitive"] == true {
            "Cookies, credentials, bodies and messages are in it as they are."
        } else {
            "Cookies and credentials in headers and URLs are left out. Bodies and messages are in it as they are."
        };
        self.traffic.notice = Some(format!(
            "Saved {n} request{s} to {}. {omitted}",
            text(&data["path"])
        ))
    }
    /// Asks for the messages that came since the last answer, while they are on screen.
    pub fn poll_frames(&mut self) {
        let on_screen = self.panel == 2 && self.tools.tab == FRAMES && !self.settings_open;
        let live = !self.archived() && self.supports("net-frames");
        if let Some(seq) = self.tools.detail
            && on_screen
            && live
        {
            if std::mem::replace(&mut self.traffic.asked, true) {
                self.traffic.missed = true;
                return;
            }
            self.client
                .request(json!({"cmd":"net_frames","seq":seq,"since":self.traffic.next}));
        }
    }
    /// Whether the answer changed anything on screen.
    pub fn frames_reply(&mut self, req: &Value, result: Result<Value, Failure>) -> bool {
        let changed = self.take_frames(req, result);
        self.traffic.asked = false;
        if std::mem::take(&mut self.traffic.missed) {
            self.poll_frames()
        }
        changed
    }
    fn take_frames(&mut self, req: &Value, result: Result<Value, Failure>) -> bool {
        if req["seq"].as_u64() != self.tools.detail
            || req["since"].as_u64() != Some(self.traffic.next)
            || self.archived()
        {
            return false;
        }
        let mut data = match result {
            Ok(data) => data,
            Err(e) => {
                let message = Some(sentence(&e.message));
                let new = self.errors[2] != message;
                self.errors[2] = message;
                return new;
            }
        };
        let first = self.traffic.next == 0;
        self.traffic.next = data["next"].as_u64().unwrap_or_default();
        self.traffic.dropped = data["dropped"].as_u64().unwrap_or_default();
        let Value::Array(new) = data["frames"].take() else {
            return first;
        };
        if new.is_empty() {
            return first;
        }
        if !first {
            self.stick(FRAMES_AREA);
        }
        self.traffic.frames.extend(new);
        let over = self.traffic.frames.len().saturating_sub(FRAMES_KEPT);
        self.traffic.frames.drain(..over);
        true
    }
    fn messages(&self) -> Vec<&Value> {
        let all = if self.archived() {
            array(&self.tools.get("net_detail")["ws"]["frames"])
        } else {
            &self.traffic.frames
        };
        let shown = self.traffic.shown;
        all.iter()
            .filter(|f| shown == 0 || (f["sent"] == true) == (shown == 1))
            .collect()
    }
    pub fn traffic_state(&self) -> Value {
        let archive = self.traffic.archive.as_ref();
        json!({
            "archive": archive.map(|a| json!({
                "name": a.name, "requests": a.model.requests.len(), "cut": a.cut,
            })),
            "blocking": self.traffic.blocking, "notice": self.traffic.notice,
            "conditions": self.tools.get("net_conditions"), "frame": self.traffic.frame,
            "frames": self.messages().into_iter().map(|f| {
                json!({"n": f["n"], "sent": f["sent"], "size": f["size"], "text": first_line(f)})
            }).collect::<Vec<_>>(),
        })
    }

    fn unsupported(&self, label: &'static str) -> Stateful<Div> {
        self.tip(
            row()
                .id(label)
                .h(px(24.))
                .px_2()
                .text_color(self.theme.subtle)
                .child(label),
            UNSUPPORTED,
        )
    }
    pub fn conditions_bar(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        if !self.supports("net-conditions") {
            return row()
                .child(self.unsupported("Throttling"))
                .child(self.unsupported("Blocking"));
        }
        let preset = self.preset();
        let label = match preset {
            "none" => "No throttling",
            "offline" => "Offline",
            id => PRESETS
                .iter()
                .find(|p| p.id == id)
                .map_or("Custom", |p| p.label),
        };
        let blocked = self.blocked().len();
        let on = blocked > 0 || self.traffic.blocking;
        row()
            .gap_1()
            .child(
                self.dropdown(label, Action::Net(NetOp::Throttle), cx)
                    .when(preset != "none", |b| b.text_color(t.warn)),
            )
            .child(self.tip(
                self.icon_toggle(
                    Icon::Ban,
                    "Block URLs",
                    on,
                    Action::Net(NetOp::Blocking),
                    cx,
                ),
                match blocked {
                    0 => "Block URLs".to_owned(),
                    1 => "1 URL pattern is blocked".to_owned(),
                    n => format!("{n} URL patterns are blocked"),
                },
            ))
    }
    /// What stands between the toolbar and the list: the archive on screen, blocked URLs, a notice.
    pub fn traffic_bars(&self, cx: &Context<Self>) -> Vec<Div> {
        let t = self.theme;
        let bar = || {
            row()
                .min_h(px(32.))
                .px_3()
                .py_1()
                .gap_2()
                .border_b_1()
                .border_color(t.border)
        };
        let mut bars = vec![];
        if let Some(archive) = &self.traffic.archive {
            bars.push(
                bar()
                    .bg(t.selection)
                    .child(icon(Icon::File).size(px(14.)).text_color(t.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.selectable(format!("Requests from {}", archive.name)))
                            .when(!archive.cut.is_empty(), |d| {
                                let cut = archive.cut.join(", ");
                                d.child(div().text_color(t.warn).child(self.selectable(format!(
                                    "The file is too large to show in full: {cut}."
                                ))))
                            }),
                    )
                    .child(self.button("Back to the app", Action::Net(NetOp::Live), cx)),
            )
        } else if self.traffic.blocking && self.supports("net-conditions") {
            let blocked = self.blocked();
            let mut list = bar()
                .flex_wrap()
                .child(div().text_color(t.muted).child("Blocked URLs"));
            for pattern in &blocked {
                let label = format!("Unblock {pattern}");
                list = list.child(
                    row()
                        .h(px(22.))
                        .max_w(px(420.))
                        .pl_2()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.bar)
                        .font_family(t.mono)
                        .text_size(px(11.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(self.selectable(pattern.clone())),
                        )
                        .child(
                            self.icon_button(
                                Icon::Close,
                                &label,
                                Action::Net(NetOp::Unblock(pattern.clone())),
                                cx,
                            )
                            .size(px(20.)),
                        ),
                )
            }
            let title = "URL pattern to block, * for any text";
            let add = Action::Prompt(title, json!({"cmd":"net-block"}), String::new());
            bars.push(list.child(self.labeled(Icon::Plus, "Add pattern", add, cx)))
        }
        if let Some(notice) = &self.traffic.notice {
            bars.push(
                bar()
                    .child(icon(Icon::Check).size(px(14.)).text_color(t.success))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.selectable(notice.clone())),
                    )
                    .child(self.icon_button(
                        Icon::Close,
                        "Dismiss",
                        Action::Net(NetOp::Dismiss),
                        cx,
                    )),
            )
        }
        bars
    }
    pub fn request_menu(&self, url: &str) -> Vec<(String, Action)> {
        let mut items = vec![("Copy URL".to_owned(), Action::CopyText(url.to_owned()))];
        if self.supports("net-conditions") && !self.archived() && url.contains("://") {
            let mut block = |label: &str, pattern| {
                items.push((label.to_owned(), Action::Net(NetOp::Block(pattern))))
            };
            block("Block this URL", url.split_whitespace().collect());
            if let Some(host) = host_pattern(url) {
                block("Block this host", host)
            }
        }
        items
    }

    pub fn frames_pane(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        if !self.archived() && !self.supports("net-frames") {
            return fill().child(self.empty(
                Icon::Message,
                "Messages are unavailable",
                "The connected app's version of Skathi does not record WebSocket messages.",
            ));
        }
        let frames = self.messages();
        let mut bar = row()
            .h(px(28.))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(t.border);
        for (i, label) in SHOWN.iter().enumerate() {
            let on = self.traffic.shown == i;
            bar = bar.child(self.chip(label, on, Action::Net(NetOp::Show(i)), cx))
        }
        let dropped = self.traffic.dropped;
        bar = bar.child(div().flex_1()).when(dropped > 0, |b| {
            b.child(
                div()
                    .text_size(px(11.))
                    .text_color(t.muted)
                    .child(self.selectable(format!("The first {dropped} are no longer kept"))),
            )
        });
        if frames.is_empty() {
            return fill().child(bar).child(self.empty(
                Icon::Message,
                "No messages",
                "What the app sends and receives over this connection appears here.",
            ));
        }
        let mono = |width: f32, value: String| {
            div()
                .w(px(width))
                .flex_none()
                .text_right()
                .text_size(px(11.))
                .text_color(t.muted)
                .child(self.selectable(value).on_button())
        };
        let mut list = div().font_family(t.mono);
        let mut open = None;
        for f in frames {
            let n = f["n"].as_u64().unwrap_or_default();
            let sent = f["sent"] == true;
            let selected = self.traffic.frame == Some(n);
            if selected {
                open = Some(f)
            }
            let (glyph, color, label) = if sent {
                (Icon::ArrowUp, t.success, "Sent")
            } else {
                (Icon::ArrowDown, t.accent, "Received")
            };
            list = list.child(
                self.clickable(
                    SharedString::from(format!("frame-{n}")),
                    Action::Net(NetOp::Frame(n)),
                    cx,
                )
                .aria_label(label)
                .h(px(22.))
                .px_2()
                .gap_2()
                .rounded(px(0.))
                .when(selected, |b| b.bg(t.selected))
                .when(!selected, |b| b.hover(move |s| s.bg(t.hover)))
                .child(icon(glyph).size(px(12.)).text_color(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(f["text"] != true, |d| d.text_color(t.muted))
                        .child(self.selectable(first_line(f)).on_button()),
                )
                .child(mono(64., size_of(&f["size"])))
                .child(mono(
                    88.,
                    f["at"].as_f64().and_then(clock).unwrap_or_default(),
                )),
            )
        }
        let item = format!("{:?}", self.tools.detail);
        fill().child(bar).child(
            row()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(self.scroll_item(FRAMES_AREA, &item, list))
                .when_some(open, |r, f| {
                    let n = &f["n"];
                    let body = if f["body"].is_null() {
                        self.empty(
                            Icon::Inbox,
                            "Not captured",
                            "The contents of Blobs over 64 KB are not read.",
                        )
                    } else {
                        self.body(&f["body"], format!("{item}/{n}"), cx)
                    };
                    r.child(
                        column()
                            .w(relative(0.45))
                            .flex_none()
                            .border_l_1()
                            .border_color(t.border)
                            .child(self.scroll_item("net-frame", &format!("{item}/{n}"), body)),
                    )
                }),
        )
    }
    pub fn socket_summary(&self, ws: &Value) -> Div {
        let count = |n: &str, size: &str| format!("{} · {}", text(&ws[n]), size_of(&ws[size]));
        let mut out = column();
        if ws["sent"].is_number() {
            out = out
                .child(self.pair("Sent", count("sent", "sentBytes")))
                .child(self.pair("Received", count("received", "receivedBytes")));
        }
        for (key, label) in [
            ("protocol", "Protocol"),
            ("closeCode", "Close code"),
            ("closeReason", "Close reason"),
        ] {
            if !ws[key].is_null() && ws[key] != "" {
                out = out.child(self.pair(label, text(&ws[key])))
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_pattern_leaves_credentials_and_paths_out() {
        assert_eq!(
            host_pattern("wss://me:pw@api.test:8443/live?x=1").as_deref(),
            Some("://api.test:8443/")
        );
        assert_eq!(
            host_pattern("https://a.test").as_deref(),
            Some("://a.test/")
        );
        assert_eq!(host_pattern("/items"), None);
        assert_eq!(host_pattern("file:///C:/a.png"), None);
    }

    #[test]
    fn a_message_shows_on_one_line() {
        let text = json!({"body":{"encoding":"utf8","data":"{\n\t\"a\":1}"}});
        assert_eq!(first_line(&text), "{  \"a\":1}");
        let bytes = json!({"body":{"encoding":"base64","data":STANDARD.encode([7u8; 90])}});
        assert_eq!(first_line(&bytes).split(' ').count(), 24);
        assert_eq!(first_line(&json!({"size":9})), "Blob");
    }
}
