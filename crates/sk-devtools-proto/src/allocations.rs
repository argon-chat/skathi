use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heap {
    pub live_bytes: f64,
    pub live_blocks: f64,
    pub delta_bytes: f64,
    pub delta_blocks: f64,
    pub allocations_since_start: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Allocations {
    pub available: bool,
    pub session: f64,
    pub recording: bool,
    pub started_at_ms: f64,
    pub elapsed_ms: f64,
    pub sample_every: f64,
    pub max_events: f64,
    pub captured_events: f64,
    pub dropped_events: f64,
    pub complete: bool,
    pub coverage: Coverage,
    pub totals: Counts,
    pub heap: Option<Heap>,
    pub rows: Vec<Row>,
    pub matched_rows: f64,
    pub truncated: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub rust: String,
    pub js: String,
    pub jsc: String,
    pub native: String,
    pub sites: String,
    pub allocator_observed: bool,
    pub buffer_bytes: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub allocated_bytes: u64,
    pub freed_bytes: u64,
    pub allocations: u64,
    pub frees: u64,
    pub live_bytes: u64,
    pub live_blocks: u64,
    pub net_bytes: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    #[serde(flatten)]
    pub counts: Counts,
    pub category: String,
    pub site: String,
    pub size_class: usize,
}
