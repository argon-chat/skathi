use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cache {
    pub dir: String,
    #[serde(rename = "maxMB")]
    pub max_mb: f64,
    pub entries: f64,
    #[serde(rename = "MB")]
    pub mb: f64,
    pub writable: bool,
    pub sealed: bool,
    pub hits: f64,
    pub revalidated: f64,
    pub stored: f64,
    pub misses: f64,
    pub bypassed: f64,
    pub evicted: f64,
    pub errors: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pool {
    pub h1: f64,
    pub h2: f64,
    pub requests: f64,
    pub reused: f64,
    pub retries: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Net {
    pub entries: Vec<Entry>,
    pub next: u64,
    pub dropped: u64,
    pub pool: Pool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub seq: f64,
    pub kind: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rid: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proto: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conn: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<String>,
    #[serde(flatten)]
    pub extra: Fields,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub body_cap: usize,
    pub budget: usize,
    pub used: usize,
    pub evicted: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exchange {
    pub entry: Entry,
    pub rid: u64,
    pub seqs: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<Message>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<Message>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<Transport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookies: Option<Cookies>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ws: Option<Socket>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub meta_truncated: bool,
    pub limits: Limits,
    #[serde(flatten)]
    pub meta: Fields,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransportInfo {
    pub protocol: String,
    pub reused: bool,
    pub connection_id: u64,
    pub remote: Option<String>,
    pub cache: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cookies {
    pub sent: Option<String>,
    pub set: Vec<String>,
    pub pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wire: Option<Vec<String>>,
    pub note: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Socket {
    pub sent: u64,
    pub received: u64,
    pub sent_bytes: f64,
    pub received_bytes: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at: Option<f64>,
    #[serde(flatten)]
    pub meta: Fields,
}

/// One message of a WebSocket.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    /// Counts the connection's messages from 1.
    pub n: u64,
    pub sent: bool,
    pub at: f64,
    /// Bytes, however much of them `body` holds.
    pub size: f64,
    pub text: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Body>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frames {
    pub frames: Vec<Frame>,
    pub next: u64,
    /// The oldest messages, no longer kept.
    pub dropped: u64,
}

/// The network the app is given while a devtools connection holds it. Rates are in kbit/s.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conditions {
    /// `none`, `offline`, the id of one of [`PRESETS`] or `custom`.
    pub preset: String,
    pub offline: bool,
    /// Milliseconds before each request.
    pub latency: f64,
    pub download: Option<f64>,
    pub upload: Option<f64>,
    pub blocked: Vec<String>,
}

pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub latency: f64,
    pub download: f64,
    pub upload: f64,
}

pub const PRESETS: [Preset; 2] = [
    Preset {
        id: "slow-3g",
        label: "Slow 3G",
        latency: 2000.,
        download: 400.,
        upload: 400.,
    },
    Preset {
        id: "fast-3g",
        label: "Fast 3G",
        latency: 562.5,
        download: 1440.,
        upload: 675.,
    },
];

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Har {
    pub path: String,
    pub entries: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub body: Option<Body>,
    #[serde(flatten)]
    pub meta: Fields,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Body {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub evicted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    pub stored: usize,
    pub truncated: bool,
    #[serde(flatten)]
    pub meta: Fields,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum CacheReply {
    Clear { freed: f64, now: Option<Cache> },
    Stats(Option<Cache>),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Entry {
    Row(Box<Row>),
    Other(Value),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Detail {
    Exchange(Box<Exchange>),
    Missing {
        entry: Entry,
        detail: (),
        note: String,
        limits: Limits,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Transport {
    Connection(TransportInfo),
    Estimate(Value),
}

pub type Fields = std::collections::BTreeMap<String, Value>;
