use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub started: bool,
    pub start_epoch_ms: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputJs {
    pub n: f64,
    pub ms: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reads {
    pub layout: f64,
    pub scroll: f64,
    pub style: f64,
    pub query: f64,
    pub style_flushes: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sync {
    pub n: f64,
    pub ms: f64,
    pub max_ms: f64,
    pub refused: f64,
    pub tail: f64,
    pub tail_free: f64,
    pub by: BTreeMap<String, f64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Restyle {
    pub n: f64,
    pub full: f64,
    pub ms: f64,
    pub max_ms: f64,
    pub nodes: f64,
    pub changed: f64,
    pub match_ms: f64,
    pub vars_ms: f64,
    pub fold_ms: f64,
    pub inline_ms: f64,
    pub store_ms: f64,
    pub selectors: f64,
    pub recompiles: f64,
    pub recompile_ms: f64,
    pub why: BTreeMap<String, f64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Build {
    pub n: f64,
    pub ms: f64,
    pub elements: f64,
    pub render_ms: f64,
    pub cache: Vec<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fonts {
    pub registered: f64,
    pub bytes: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Observers {
    pub n: f64,
    pub rounds: f64,
    pub relayouts: f64,
    pub relayout_ms: f64,
    pub ms: f64,
    pub loop_errors: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub frames: f64,
    pub over16ms: f64,
    pub over33ms: f64,
    pub over100ms: f64,
    pub sum_dur_ms: f64,
    pub pump_ms: f64,
    pub js_ms: f64,
    pub input_js_ms: f64,
    pub render_ms: f64,
    pub dom_ops: BTreeMap<String, f64>,
    pub layout_reads: f64,
    pub style_reads: f64,
    pub style_flushes: f64,
    pub queries: f64,
    pub sync: SyncTotals,
    pub observers: Observers,
    pub restyle: RestyleTotals,
    pub build: BuildTotals,
    pub draw: Draw,
    pub text: Text,
    pub resample: Resample,
    pub fonts_registered: f64,
    pub img_srcs: f64,
    pub longest: Vec<LongFrame>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncTotals {
    pub n: f64,
    pub ms: f64,
    pub max_ms: f64,
    pub refused: f64,
    pub tail: f64,
    pub tail_free: f64,
    pub max_per_frame: f64,
    pub by: BTreeMap<String, f64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestyleTotals {
    pub n: f64,
    pub full: f64,
    pub ms: f64,
    pub match_ms: f64,
    pub nodes: f64,
    pub changed: f64,
    pub recompiles: f64,
    pub recompile_ms: f64,
    pub why: BTreeMap<String, f64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildTotals {
    pub n: f64,
    pub ms: f64,
    pub elements: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draw {
    pub n: f64,
    pub layout_req: f64,
    pub taffy: f64,
    pub prepaint: f64,
    pub paint: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Text {
    pub lookups: f64,
    pub shapes: f64,
    pub shape_ms: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resample {
    pub sync: f64,
    pub sync_ms: f64,
    pub r#async: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LongFrame {
    pub t: f64,
    pub dur: f64,
    pub pump: f64,
    pub js: f64,
    pub input_js: f64,
    pub sync: f64,
    pub sync_ms: f64,
    pub restyle_ms: f64,
    pub restyle_full: f64,
    pub recompile_ms: f64,
    pub build_ms: f64,
    pub draws: f64,
    pub taffy: f64,
    pub prepaint: f64,
    pub paint: f64,
    pub shape_ms: f64,
    pub dom: f64,
    pub marks: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FramePage {
    pub session_id: f64,
    pub recording: bool,
    pub total: f64,
    pub offset: f64,
    pub next_offset: Option<usize>,
    pub frames: Vec<RecordedFrame>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameDetail {
    pub session_id: f64,
    pub frame: RecordedFrame,
    pub offset: f64,
    pub total: f64,
    pub next_offset: Option<usize>,
    pub truncated: bool,
    pub spans: Vec<Span>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub recording: bool,
    pub session_id: f64,
    pub start_epoch_ms: f64,
    pub frame_count: f64,
    pub dropped_frames: f64,
    pub dropped_spans: f64,
    pub limits: Limits,
    pub timing: String,
    pub coverage: Coverage,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub frames: f64,
    pub spans_per_frame: f64,
    pub total_spans: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub javascript: String,
    pub microtasks: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedFrame {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
    pub id: f64,
    pub start_ms: f64,
    pub duration_ms: f64,
    pub cpu_ms: f64,
    pub span_count: f64,
    pub dropped_spans: f64,
    pub categories: Vec<Category>,
    pub hints: Vec<Hint>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub category: String,
    pub self_ms: f64,
    pub total_ms: f64,
    pub count: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub start_epoch_ms: f64,
    pub elapsed_ms: f64,
    pub frames_total: f64,
    pub frames_stored: usize,
    pub frames_idle: f64,
    pub dropped: f64,
    pub summary: Summary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<Vec<Frame>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hint {
    pub code: String,
    pub severity: String,
    pub message: String,
    pub count: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_id: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Callsite {
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub function: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Span {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<f64>,
    pub id: f64,
    pub parent_id: Option<f64>,
    pub category: String,
    pub name: String,
    pub start_ms: f64,
    pub duration_ms: f64,
    pub self_ms: f64,
    pub depth: f64,
    pub count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callsite: Option<Callsite>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub counters: BTreeMap<String, f64>,
}

#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub t: f64,
    pub dur: f64,
    pub pump: f64,
    pub js: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_before: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_js: Option<InputJs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dom: Option<BTreeMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<Reads>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<Sync>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observers: Option<Observers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restyle: Option<Restyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<Build>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draw: Option<Draw>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<Text>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resample: Option<Resample>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fonts: Option<Fonts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub img_srcs: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpanRange {
    pub session_id: f64,
    pub from_ms: f64,
    pub to_ms: f64,
    pub min_ms: f64,
    pub truncated: bool,
    pub spans: Vec<Span>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Trace {
    Started(Started),
    Report(Box<Report>),
    Marked { marked: bool },
    Status(Status),
    Frames(FramePage),
    Frame(FrameDetail),
    Range(SpanRange),
}
