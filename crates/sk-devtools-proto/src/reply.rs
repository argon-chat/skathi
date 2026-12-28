use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

fn is_main_source(s: &str) -> bool {
    s == "main"
}
fn main_source() -> String {
    "main".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Completion {
    pub items: Vec<String>,
    pub from: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StyleEdit {
    pub node: u32,
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ping {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proto: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// Why the features have no `debug`, and what to run instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_debugger: Option<String>,
    pub pid: u32,
    /// Milliseconds since the epoch; with the process id it names one run of the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<u64>,
    pub root: u32,
    pub entry_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Viewport {
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: u32,
    pub tag: String,
    pub classes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub bounds: Option<Bounds>,
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub group_anchor: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Query {
    pub count: usize,
    #[serde(flatten)]
    pub matches: Matches,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Text {
    pub id: u32,
    pub text: String,
    pub source: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tree {
    pub id: u32,
    pub kind: String,
    pub tag: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listeners: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    pub bounds: Option<Bounds>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Option<Tree>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Styles {
    pub id: u32,
    pub hovered: bool,
    pub painted_text_lines: Vec<Bounds>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub css: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inline: Vec<Declaration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
    pub computed: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Declaration {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    pub property: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub important: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub selector: String,
    pub specificity: u32,
    pub order: u32,
    pub state: String,
    pub declarations: Vec<Declaration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ancestor_state: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pseudo: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rules {
    pub id: u32,
    pub count: usize,
    pub rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pick {
    pub x: f32,
    pub y: f32,
    pub inside_window: bool,
    pub window: u64,
    pub viewport: Viewport,
    pub path: Vec<u32>,
    pub node: Option<NodeMatch>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Picker {
    pub generation: u64,
    pub active: bool,
    pub selected: bool,
    pub cancelled: bool,
    pub x: f32,
    pub y: f32,
    pub inside_window: bool,
    pub path: Vec<u32>,
    pub node: Option<NodeMatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Click {
    pub id: u32,
    pub at: Point,
    pub default_prevented: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scroll {
    pub id: u32,
    pub scroll_left: f32,
    pub scroll_top: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Focus {
    pub id: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ime {
    pub node: u32,
    pub value: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Input {
    pub node: u32,
    pub delivered: usize,
    pub value: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pen {
    pub x: f32,
    pub y: f32,
    pub kind: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Touch {
    pub x: f32,
    pub y: f32,
    pub kind: String,
    pub id: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mouse {
    pub x: f32,
    pub y: f32,
    pub kind: String,
    pub focused: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wheel {
    pub x: f32,
    pub y: f32,
    pub dx: f32,
    pub dy: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pinch {
    pub x: f32,
    pub y: f32,
    pub default_prevented: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heartbeat {
    pub renewed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Awake {
    /// This connection holds the app awake.
    pub requested: bool,
    /// Every hold in force, from any connection: `setting`, `recording`.
    pub holds: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogStyle {
    pub at: usize,
    pub css: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objects: Option<Vec<usize>>,
    #[serde(default = "main_source", skip_serializing_if = "is_main_source")]
    pub source: String,
    pub seq: u64,
    /// Milliseconds since the host started.
    pub at: u64,
    /// The wall clock, in ms since the epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<f64>,
    pub kind: String,
    pub text: String,
    pub styles: Option<Vec<LogStyle>>,
    /// Where `console.trace`, `error`, `warn` or `assert` was called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<crate::console::Table>,
    /// The entry opens a group: `open` or `collapsed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// How many groups of its source the entry is in; absent for lines the host wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Logs {
    pub entries: Vec<LogEntry>,
    pub next: u64,
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspector {
    pub window: Option<u64>,
    pub pid: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Appearance {
    pub window: Option<String>,
    pub effective: Option<String>,
    pub app: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub id: u64,
    pub kind: String,
    pub title: String,
    pub root: u32,
    pub viewport: Viewport,
    pub scale: f32,
    pub focused: bool,
    pub hovered: bool,
    pub screen: Bounds,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<Appearance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Windows {
    pub windows: Vec<Window>,
    pub pid: u32,
    pub inspectors: Vec<Inspector>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Raise {
    pub raised: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub hwnd: String,
    pub backend: String,
    pub client_x: i32,
    pub client_y: i32,
    pub scale: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_alpha: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub iconic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageEntry {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerHold {
    pub reason: String,
    pub level: String,
    pub owner: String,
    pub held_ms: u64,
    pub backend: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Power {
    pub scheme: String,
    pub pressure: String,
    pub on_battery: bool,
    pub holds: Vec<PowerHold>,
    pub scheme_override: Option<String>,
    pub pressure_override: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootScript {
    pub label: String,
    pub scripts: u32,
    pub ms: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wave {
    pub quiet: bool,
    pub raf_fired: u32,
    pub raf_pending: u32,
    pub next_work_ms: Option<f64>,
    pub js_ms: f64,
    pub audio: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Idle {
    pub enabled: bool,
    pub streak: u32,
    pub wait_ms: Option<f64>,
    pub on_demand: bool,
    pub moved: bool,
    pub animating: bool,
    pub focused: bool,
    pub wave: Option<Wave>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Perf {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resident_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub js_heap_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_bytes: Option<u64>,
    pub frames: u64,
    pub process_replies: u64,
    pub process_reply_frames: u64,
    pub max_process_reply_frames: u64,
    pub uptime_ms: f32,
    pub boot_ms: Option<f32>,
    pub boot_js: Vec<BootScript>,
    pub avg_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    pub fps: f32,
    pub budget_ms: Option<f64>,
    pub samples: Vec<f64>,
    pub work: Vec<f64>,
    pub flags: Vec<u8>,
    pub work_p50_ms: f64,
    pub work_p95_ms: f64,
    pub work_max_ms: f64,
    pub paced_share: f32,
    pub drew_share: f32,
    pub throttled_share: f32,
    pub idle: Option<Idle>,
    pub nodes: u32,
    pub builds: u64,
    pub presents: u64,
    pub container_relayouts: u64,
    pub containers_moved: u64,
    pub scroll_chain: u32,
    pub windows: usize,
    pub phases: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inspector_ms: Option<BTreeMap<String, f64>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionState {
    pub name: String,
    pub state: String,
    pub prompts: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub name: String,
    pub decision: String,
    pub at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Permissions {
    pub states: Vec<PermissionState>,
    pub decisions: Vec<Decision>,
    pub file: Option<String>,
    pub package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolates: Option<Vec<Isolate>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reset {
    pub reset: Vec<String>,
    pub now: Permissions,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IsolateLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_time: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IsolateNet {
    pub fetch: Vec<String>,
    pub websocket: Vec<String>,
    pub tcp: Vec<String>,
    pub cookies: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IsolateFs {
    pub read: Vec<String>,
    pub write: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedPool {
    pub index: usize,
    pub name: String,
    pub slots: u32,
    pub slot_size: u64,
    pub mapped: u64,
    pub free: u32,
    pub app: u32,
    pub isolate: u32,
    pub state: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Isolate {
    pub id: u64,
    pub name: String,
    pub level: String,
    pub state: String,
    pub limits: IsolateLimits,
    #[serde(flatten)]
    pub running: Option<Running>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub wasm: bool,
    pub modules: Vec<String>,
    pub expose: Vec<String>,
    pub net: IsolateNet,
    pub fs: IsolateFs,
    pub partition: Option<String>,
    pub usage: Option<BTreeMap<String, u64>>,
    pub shared: Vec<SharedPool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogInfo {
    pub id: u64,
    pub window: u64,
    pub what: String,
    pub kind: String,
    #[serde(flatten)]
    pub details: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum NodeMatch {
    Live(Node),
    Gone { id: u32, gone: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Matches {
    Ids { ids: Vec<u32> },
    Nodes { nodes: Vec<NodeMatch> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Highlight {
    Cleared {
        cleared: bool,
    },
    Node {
        id: u32,
        bounds: Option<Bounds>,
        painted: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum PickReply {
    Poll(Pick),
    State(Picker),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Key {
    Input(Input),
    Delivered { delivered: usize },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Drag {
    Effect { drop_effect: String },
    Acknowledged(bool),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Eval {
    Result { value: Value, r#type: String },
    Exception { exception: String, stack: String },
    Raw(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Storage {
    List {
        area: String,
        length: usize,
        entries: Vec<StorageEntry>,
    },
    Set {
        area: String,
        key: String,
        value: String,
    },
    Removed {
        area: String,
        key: String,
        removed: bool,
    },
    Cleared {
        area: String,
        cleared: bool,
        length: usize,
    },
    Other(Value),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Dialog {
    List(Vec<DialogInfo>),
    Answer { id: u64, answered: usize },
    Choose { id: u64, chose: String },
    Color { id: u64, color: String },
    Cancel { id: u64, cancelled: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum PermissionReply {
    List(Permissions),
    Reset(Reset),
}

/// What `clear-data` did, by the names of its arguments.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ClearData {
    pub cleared: Vec<String>,
    /// The databases deleted.
    pub databases: Vec<String>,
    /// The databases the app had in use: emptied, and still there.
    #[serde(default)]
    pub emptied: Vec<String>,
    pub failed: Vec<ClearFailure>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClearFailure {
    pub what: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    pub error: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomEdit {
    pub node: u32,
    /// The request that reverses this edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<Value>,
    /// What `outer-html` and `selector` produce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Forced {
    pub node: u32,
    pub states: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Emulation {
    /// The window's content size now, CSS px.
    pub width: f32,
    pub height: f32,
    /// The size to go back to, while one is emulated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resized_from: Option<Viewport>,
    /// The window's device pixel ratio now; absent where it cannot be overridden.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpr: Option<f32>,
    /// The display's own, while one is emulated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_dpr: Option<f32>,
    pub cpu: f64,
    /// How far each frame moves the animations on, in ms, while that is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<f64>,
    /// Media features the inspector overrides, by feature name.
    #[serde(default)]
    pub media: BTreeMap<String, String>,
}

/// The overlays drawn over one window until the connection that asked for them closes.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rendering {
    /// The window they are on, while any is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<f64>,
    pub paint: bool,
    pub shifts: bool,
    pub layers: bool,
    pub hits: bool,
    pub meter: bool,
    /// The frames of the last second, with the meter on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
    /// The work of the last frame drawn, with the meter on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_ms: Option<f64>,
}

pub type MousePressure = bool;
pub type Media = bool;
pub type Isolates = Vec<Isolate>;
