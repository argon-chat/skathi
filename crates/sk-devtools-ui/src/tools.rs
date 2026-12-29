use super::*;
use crate::settings::OVERLAYS;
use sk_devtools_client::{Failure, Network};

pub const FRAME_PAGE: u64 = 240;
pub fn frame_page(offset: u64) -> Value {
    json!({"cmd":"trace","op":"frames","limit":FRAME_PAGE,"offset":offset})
}
pub fn count(n: &Value) -> u64 {
    n.as_f64().unwrap_or_default() as u64
}
pub const SECTIONS: &[&str] = &[
    "Local storage",
    "Session storage",
    "IndexedDB",
    "Windows",
    "Isolates & workers",
    "Permissions",
    "Power holds",
    "Media",
    "Dialogs",
    "Effects",
    "GPU shaders",
];
pub const NET_TABS: &[&str] = &["Headers", "Timing", "Request", "Response", "Messages"];
pub const COLUMNS: &[&str] = &[
    "Name",
    "Status",
    "Method",
    "Type",
    "Size",
    "Time",
    "Waterfall",
];
#[derive(Clone)]
pub struct Slider {
    pub req: Value,
    pub left: f32,
    pub min: f64,
    pub max: f64,
    pub component: usize,
    pub values: Vec<Value>,
}
impl Slider {
    pub fn update(&self, x: f32) -> Value {
        let mut req = self.req.clone();
        let mut values = self.values.clone();
        let n = self.min + (self.max - self.min) * ((x - self.left) as f64 / 160.).clamp(0., 1.);
        values[self.component] = n.into();
        req["value"] = Value::Array(values).to_string().into();
        req
    }
}
/// A request that destroys an app's data, with what to say before it is sent.
#[derive(Clone, Debug)]
pub struct Confirm {
    pub title: String,
    pub body: String,
    pub button: &'static str,
    pub req: Value,
}
/// The `clear-data` arguments with their names and what they hold.
pub const SITE_DATA: [(&str, &str, &str); 4] = [
    ("storage", "Local and session storage", ""),
    (
        "indexeddb",
        "IndexedDB",
        "Every database. One the app has open is emptied and stays.",
    ),
    (
        "caches",
        "Caches",
        "The HTTP cache. Skathi apps have no Cache Storage.",
    ),
    (
        "permissions",
        "Permissions",
        "Answers given to the app's prompts",
    ),
];

fn sets_overlays(req: &Value) -> bool {
    OVERLAYS.iter().any(|(name, ..)| req[*name].is_boolean())
}

pub struct Tools {
    /// The requests to switch overlays without a reply: until the last, replies are out of date.
    pub overlays: u32,
    pub net: Network,
    pub detail: Option<u64>,
    pub tab: usize,
    pub format: usize,
    pub slider: Option<Slider>,
    pub resize: Option<(usize, f32, f32)>,
    pub widths: [f32; 7],
    pub section: usize,
    pub data: BTreeMap<String, Value>,
    pub prompt: Option<(&'static str, Value)>,
    pub confirm: Option<Confirm>,
    pub frame: Option<u64>,
    pub waiting: bool,
    pub lease: Option<std::time::Instant>,
    pub database: String,
    pub store: String,
    /// The cursor the page of records on screen was read from.
    pub after: Value,
    pub media: BTreeMap<String, String>,
}
impl Default for Tools {
    fn default() -> Self {
        Self {
            overlays: 0,
            net: Network::default(),
            detail: None,
            tab: 0,
            format: 0,
            slider: None,
            resize: None,
            widths: [316., 82., 88., 94., 96., 104., 270.],
            section: 0,
            data: BTreeMap::new(),
            prompt: None,
            confirm: None,
            frame: None,
            waiting: false,
            lease: None,
            database: String::new(),
            store: String::new(),
            after: Value::Null,
            media: BTreeMap::new(),
        }
    }
}
impl Tools {
    pub fn get(&self, key: &str) -> &Value {
        self.data.get(key).unwrap_or(&Value::Null)
    }
    pub fn state(&self) -> Value {
        json!({"section":SECTIONS[self.section],"tab":NET_TABS[self.tab],"detail":self.detail,"data":self.data,"frame":self.frame,"media":self.media})
    }
    /// Goes back to the list of databases.
    fn leave_database(&mut self) {
        self.database.clear();
        self.store.clear();
        self.after = Value::Null;
        self.data.remove("records");
        self.data.remove("schema");
    }
    pub fn back(&mut self) -> bool {
        match self.section {
            2 if !self.store.is_empty() => {
                self.store.clear();
                self.data.remove("records");
                true
            }
            2 if !self.database.is_empty() => {
                self.database.clear();
                self.data.remove("schema");
                true
            }
            3 => self.data.remove("screenshot").is_some(),
            9 => self.data.remove("node").is_some(),
            _ => false,
        }
    }
}
pub fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
pub fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "—".into(),
        Value::Number(n) => n.as_f64().unwrap_or_default().to_string(),
        _ => v.to_string(),
    }
}
pub fn bytes(n: f64) -> String {
    if n >= 1048576. {
        format!("{:.1} MB", n / 1048576.)
    } else if n >= 1024. {
        format!("{:.1} KB", n / 1024.)
    } else {
        format!("{n:.0} B")
    }
}
/// One readable sentence from a host message: capitalised, one full stop.
pub fn sentence(message: &str) -> String {
    let body = message.trim().trim_end_matches(['.', '!', ' ']);
    let mut chars = body.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => "The request failed.".into(),
    }
}
pub fn request(cmd: &str, op: &str) -> Action {
    Action::Send(json!({"cmd":cmd,"op":op}))
}
impl Inspector {
    pub fn sources(&self) -> Vec<String> {
        let mut choices = std::collections::BTreeSet::from(["main".to_owned()]);
        choices.extend(array(self.tools.get("sources")).iter().map(text));
        choices.extend(self.model.logs.iter().map(|l| l.source.clone()));
        choices.extend(
            self.net_model()
                .requests
                .iter()
                .filter_map(|row| match row {
                    sk_devtools_proto::network::Entry::Row(row) => {
                        Some(sk_devtools_client::source(row).into())
                    }
                    _ => None,
                }),
        );
        std::iter::once("All sources".into())
            .chain(choices)
            .collect()
    }
    pub fn load_panel(&mut self) {
        self.errors[self.panel] = None;
        if matches!(self.panel, 1 | 2 | 4 | 5) && self.version >= 2 {
            self.client.request(json!({"cmd":"sources"}))
        }
        match self.panel {
            2 => {
                self.send_tool(json!({"cmd":"net_cache","op":"stats"}));
                self.load_traffic()
            }
            3 => {
                self.client.request(json!({"cmd":"perf"}));
                self.send_tool(json!({"cmd":"trace","op":"recording-status"}))
            }
            4 => {
                self.send_tool(json!({"cmd":"mem","regions":true}));
                self.send_tool(json!({"cmd":"allocations","op":"status"}));
                self.heap_load()
            }
            5 => {
                let cmd = [
                    "storage",
                    "storage",
                    "indexeddb",
                    "windows",
                    "isolates",
                    "permissions",
                    "power",
                    "",
                    "dialog",
                    "effects",
                    "shaders",
                ][self.tools.section];
                let tools = &self.tools;
                if cmd == "indexeddb" && !tools.store.is_empty() {
                    let mut req = json!({"cmd":cmd,"op":"records","database":tools.database,"store":tools.store});
                    if !tools.after.is_null() {
                        req["after"] = tools.after.clone();
                    }
                    self.send_tool(req)
                } else if cmd == "indexeddb" && !tools.database.is_empty() {
                    self.send_tool(json!({"cmd":cmd,"op":"schema","database":tools.database}))
                } else if cmd == "storage" {
                    self.send_tool(json!({"cmd":cmd,"area":if self.tools.section==0{"local"}else{"session"},"op":"list"}))
                } else if !cmd.is_empty() && !(cmd == "isolates" && self.mini_aot()) {
                    self.send_tool(json!({"cmd":cmd,"op":"list"}))
                }
            }
            crate::components::COMPONENTS => self.components_refresh(),
            crate::issues::ISSUES => self.issues_refresh(),
            _ => {}
        }
    }
    pub fn trace_frames(&mut self) {
        let next = self.app_timeline().frames.len() as u64;
        self.send_tool(frame_page(next))
    }
    pub fn send_tool(&mut self, mut req: Value) {
        if (req["cmd"] == "trace" && req["op"] == "recording-start")
            || (req["cmd"] == "allocations" && req["op"] == "start")
        {
            req["leaseMs"] = 15000.into();
            self.tools.lease = Some(std::time::Instant::now())
        }
        if matches!(req["cmd"].as_str(), Some("emulate" | "rendering")) && req["window"].is_null() {
            req["window"] = self.window.into()
        }
        if let Some(panel) = owner(&req) {
            self.errors[panel] = None
        }
        match (
            req["cmd"].as_str().unwrap_or_default(),
            req["op"].as_str().unwrap_or_default(),
        ) {
            ("net_detail", _) => {
                let seq = req["seq"].as_u64();
                if self.tools.detail != seq {
                    self.tools.data.remove("net_detail");
                    self.tools.tab = 0;
                    self.tools.format = 0;
                    self.traffic.close();
                }
                self.tools.detail = seq;
                if let Some(detail) = self.archived_detail(seq) {
                    self.tools.data.insert("net_detail".into(), detail);
                    return;
                }
            }
            ("trace", "recording-start") => {
                self.recording_started();
                self.timeline.reset();
                self.timeline.live = false;
                self.tools.frame = None;
                self.tools.data.remove("frame");
                self.tools.data.remove("frames");
            }
            ("trace", "frames") => self.tools.waiting = true,
            ("trace", "frame") => {
                self.tools.frame = req["frameId"].as_u64();
                self.tools.data.remove("frame");
            }
            ("indexeddb", "list") => {
                self.tools.database.clear();
                self.tools.store.clear();
                self.tools.data.remove("records");
                self.tools.data.remove("schema");
            }
            ("indexeddb", "schema") => {
                self.tools.database = text(&req["database"]);
                self.tools.store.clear();
                self.tools.data.remove("records");
            }
            ("indexeddb", "records") => {
                let store = text(&req["store"]);
                if self.tools.store != store {
                    self.tools.store = store;
                    self.tools.after = Value::Null;
                }
            }
            ("rendering", _) if sets_overlays(&req) => {
                // A second toggle or a switch of the window may come before the reply.
                let shown = self.tools.data.entry("rendering".into());
                let shown = shown.or_insert_with(|| json!({}));
                for (name, ..) in OVERLAYS {
                    if req[name].is_boolean() {
                        shown[name] = req[name].clone();
                    }
                }
                self.tools.overlays += 1;
            }
            _ => {}
        }
        self.client.request(req)
    }
    pub fn tool_reply(&mut self, req: &Value, result: &Result<Value, Failure>) -> bool {
        let Some(panel) = owner(req) else {
            return false;
        };
        let cmd = req["cmd"].as_str().unwrap_or_default();
        let op = req["op"].as_str().unwrap_or_default();
        if cmd == "trace" && op == "frames" {
            self.tools.waiting = false
        }
        if (cmd == "net_detail" && (req["seq"].as_u64() != self.tools.detail || self.archived()))
            || (cmd == "trace" && op == "frame" && req["frameId"].as_u64() != self.tools.frame)
            || (cmd == "indexeddb"
                && req["database"].is_string()
                && req["database"] != self.tools.database)
            || (cmd == "indexeddb" && req["store"].is_string() && req["store"] != self.tools.store)
        {
            return true;
        }
        let overlays = cmd == "rendering" && sets_overlays(req);
        if overlays {
            self.tools.overlays = self.tools.overlays.saturating_sub(1);
        }
        if cmd == "rendering" && self.tools.overlays > 0 && result.is_ok() {
            return true;
        }
        let mut data = match result {
            Err(e) if e.unavailable => {
                let key = if cmd == "storage" {
                    req["area"].as_str().unwrap_or("local")
                } else {
                    cmd
                };
                self.tools
                    .data
                    .insert(key.to_owned(), json!({"unavailable": sentence(&e.message)}));
                return true;
            }
            Err(e) => {
                if cmd == "components" && matches!(op, "tree" | "") {
                    self.comps.waiting = false;
                }
                if cmd == "issues" {
                    self.issues.waiting = false;
                }
                if overlays {
                    self.client
                        .request(json!({"cmd":"rendering","window":req["window"]}));
                }
                self.errors[panel] = Some(sentence(&e.message));
                return true;
            }
            Ok(v) => v.clone(),
        };
        match cmd {
            "components" => {
                self.components_reply(req, data);
                return true;
            }
            "issues" => {
                self.issues_reply(data);
                return true;
            }
            "net_har" => {
                self.har_reply(req, &data);
                return true;
            }
            "force-state" => {
                self.forced_reply(&data);
                return true;
            }
            "emulate" => {
                self.tools.media =
                    serde_json::from_value(data["media"].clone()).unwrap_or_default();
                self.tools.data.insert("emulate".into(), data);
                return true;
            }
            _ => {}
        }
        let mut key = cmd;
        match (cmd, op) {
            ("storage", "set" | "remove" | "clear") => {
                self.client
                    .request(json!({"cmd":cmd,"op":"list","area":req["area"]}));
            }
            ("storage", _) => key = req["area"].as_str().unwrap_or("local"),
            ("permissions", "reset") | ("net_cache", "clear") => data = data["now"].take(),
            ("media", _) => {
                self.tools
                    .media
                    .insert(text(&req["feature"]), text(&req["value"]));
            }
            ("dialog", "answer" | "choose" | "cancel") => {
                self.client.request(json!({"cmd":"dialog","op":"list"}));
            }
            ("allocations", "snapshot") => self.memory.snapshots.push(data.clone()),
            ("allocations", "start") => {
                self.memory.snapshots.clear();
                self.memory.base = None;
            }
            ("effects", "node") => key = "node",
            ("effects", "set" | "reset") => {
                self.client.request(json!({"cmd":"effects","op":"list"}));
                self.client
                    .request(json!({"cmd":"effects","op":"node","node":req["node"]}));
            }
            ("idb-edit", _) => {
                let (db, store) = (&req["database"], &req["store"]);
                let tools = &mut self.tools;
                if op == "delete" {
                    if *db == tools.database {
                        tools.leave_database()
                    }
                    self.client.request(json!({"cmd":"indexeddb","op":"list"}));
                } else {
                    self.client
                        .request(json!({"cmd":"indexeddb","op":"schema","database":db}));
                    self.client.request(
                        json!({"cmd":"indexeddb","op":"records","database":db,"store":store}),
                    );
                }
                return true;
            }
            ("clear-data", _) => {
                self.cleared(req, &data);
                return true;
            }
            ("indexeddb", "schema") => key = op,
            ("indexeddb", "records") => {
                key = op;
                self.tools.after = req["after"].clone();
            }
            ("trace", "frames" | "frame" | "spans") => {
                key = op;
                if data["sessionId"] != self.tools.get("trace")["sessionId"] {
                    if op == "spans" {
                        self.app_timeline().loading = false;
                    }
                    return true;
                }
                match op {
                    "spans" => {
                        self.app_timeline().ingest_spans(&data);
                        return true;
                    }
                    "frames" => {
                        self.app_timeline().merge(&data);
                        let offset = count(&data["offset"]) as usize;
                        if offset > 0
                            && let Some(prev) = self.tools.data.get_mut("frames")
                            && prev["sessionId"] == data["sessionId"]
                            && let Some(first) = prev["frames"].as_array_mut()
                            && first.len() >= offset
                            && let Some(page) = data["frames"].as_array_mut()
                        {
                            first.truncate(offset);
                            first.append(page);
                            *page = std::mem::take(first);
                            data["offset"] = 0.into();
                        }
                        if let Some(next) = data["nextOffset"].as_u64() {
                            self.send_tool(frame_page(next));
                        }
                    }
                    _ => {
                        let offset = count(&data["offset"]);
                        if offset > 0 {
                            let Some(prev) = self.tools.data.get_mut("frame") else {
                                return true;
                            };
                            if count(&prev["nextOffset"]) != offset {
                                return true;
                            }
                            if let (Some(first), Some(rest)) =
                                (prev["spans"].as_array_mut(), data["spans"].as_array_mut())
                            {
                                first.append(rest);
                                std::mem::swap(first, rest);
                            }
                        } else {
                            let id = count(&data["frame"]["id"]);
                            let timeline = self.app_timeline();
                            if let Some(i) = timeline.frames.iter().position(|f| f.id == id) {
                                let f = &timeline.frames[i];
                                let (start, end) = (f.start, f.start + f.dur);
                                let (a, b) = timeline.visible();
                                if start < a || end > b {
                                    let half = (b - a) / 2.;
                                    let mid = (start + end) / 2.;
                                    timeline.set_view(mid - half, mid + half);
                                }
                                timeline.live = false;
                                timeline.selected = Some(timeline::Hit::Frame(i));
                            }
                        }
                        if let Some(next) = data["nextOffset"].as_u64().filter(|n| *n > offset) {
                            self.client.request(json!({
                                "cmd":"trace", "op":"frame", "frameId":req["frameId"], "offset":next, "limit":1000
                            }));
                        }
                    }
                }
            }
            ("trace", "mark") => {
                self.trace_frames();
                return true;
            }
            ("trace", "recording-stop") => {
                let timeline = self.app_timeline();
                timeline.live = false;
                timeline.loaded = None;
                timeline.view = None;
                timeline.range = None;
                if count(&data["frameCount"]) > 0 {
                    self.trace_frames();
                }
            }
            ("trace", _) if count(&data["frameCount"]) > 0 => self.trace_frames(),
            _ => {}
        }
        self.tools.data.insert(key.to_owned(), data);
        if matches!(key, "allocations" | "trace")
            && self.tools.get("trace")["recording"] != true
            && self.tools.get("allocations")["recording"] != true
        {
            self.tools.lease = None;
        }
        true
    }
    /// Reads again what a `clear-data` changed, and says what it could not clear.
    fn cleared(&mut self, req: &Value, data: &Value) {
        for area in ["local", "session"] {
            self.client
                .request(json!({"cmd":"storage","op":"list","area":area}));
        }
        self.client
            .request(json!({"cmd":"permissions","op":"list"}));
        if req["indexeddb"] == true {
            self.tools.leave_database();
            self.client.request(json!({"cmd":"indexeddb","op":"list"}));
        }
        let failed: Vec<_> = array(&data["failed"])
            .iter()
            .map(|f| {
                let what = SITE_DATA
                    .iter()
                    .find(|(key, ..)| f["what"] == *key)
                    .map_or_else(|| text(&f["what"]), |(_, name, _)| (*name).to_owned());
                let name = match f["database"].as_str() {
                    Some(db) => format!("{what} “{db}”"),
                    None => what,
                };
                format!("{name}: {}", sentence(&text(&f["error"])))
            })
            .collect();
        if !failed.is_empty() {
            self.errors[5] = Some(failed.join(" "))
        }
    }
    pub fn heading(&self, label: impl Into<SharedString>) -> Div {
        let t = self.theme;
        row()
            .h(px(28.))
            .px_3()
            .bg(t.bar)
            .border_b_1()
            .border_color(t.border)
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.muted)
            .child(label.into())
    }
    pub fn pair(&self, label: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
        let t = self.theme;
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
                    .text_color(t.muted)
                    .truncate()
                    .child(self.selectable(label)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_color(t.text)
                    .child(self.selectable(value)),
            )
    }
    pub fn toolbar(&self) -> Div {
        row()
            .h(px(32.))
            .flex_none()
            .px_2()
            .gap_1()
            .bg(self.theme.bar)
            .border_b_1()
            .border_color(self.theme.border)
    }
    pub fn note(&self, label: impl Into<SharedString>) -> Div {
        div()
            .p_3()
            .text_color(self.theme.muted)
            .child(self.selectable(label))
    }
}
pub fn owner(req: &Value) -> Option<usize> {
    Some(match req["cmd"].as_str()? {
        "sources" => 1,
        "net_detail" | "net_cache" | "net_conditions" | "net_har" => 2,
        "trace" => 3,
        "mem" | "allocations" => 4,
        "storage" | "indexeddb" | "screenshot" | "permissions" | "power" | "dialog"
        | "isolates" | "media" | "effects" | "shaders" | "idb-edit" | "emulate" | "rendering"
        | "clear-data" => 5,
        "dom-edit" | "force-state" => 0,
        "components" => crate::components::COMPONENTS,
        "issues" => crate::issues::ISSUES,
        _ => return None,
    })
}
