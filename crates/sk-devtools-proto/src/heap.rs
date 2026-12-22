use serde::{Deserialize, Serialize};

/// A snapshot the app holds until `drop`, `clear` or the end of the inspector's connection.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub id: f64,
    /// main, worker:<id> or isolate:<id>.
    pub source: String,
    /// Node ids match between snapshots of one source with the same epoch.
    pub epoch: f64,
    pub taken_at_ms: f64,
    /// How long the source's thread stood still.
    pub pause_ms: f64,
    /// What `read` transfers, gzipped.
    pub bytes: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chunk {
    /// Base64.
    pub data: String,
    pub next_offset: Option<f64>,
}

/// The objects of one constructor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub name: String,
    pub count: f64,
    pub size: f64,
    /// What would be freed with them.
    pub retained: f64,
    /// Made by the engine for itself: code, shapes, scopes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub internal: bool,
    /// Against the base snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<Change>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub added: f64,
    pub removed: f64,
    pub added_size: f64,
    pub removed_size: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub objects: f64,
    pub size: f64,
    pub total: f64,
    pub groups: Vec<Group>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Object {
    pub node: u32,
    pub name: String,
    pub size: f64,
    pub retained: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Objects {
    pub total: f64,
    pub objects: Vec<Object>,
}

/// An object and how it refers to the one before it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub node: u32,
    pub name: String,
    pub edge: String,
}

/// From a retainer of the object up to the root.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Path {
    pub steps: Vec<Step>,
    /// Steps left out of a long path, after `steps[omitted_at]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted: Option<Omitted>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Omitted {
    pub after: u32,
    pub count: u32,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Retainers {
    pub object: Object,
    /// How many objects refer to it.
    pub retainers: f64,
    pub paths: Vec<Path>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct List {
    pub snapshots: Vec<Snapshot>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Dropped {
    pub dropped: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Heap {
    Snapshot(Snapshot),
    Chunk(Chunk),
    Summary(Summary),
    Retainers(Retainers),
    Objects(Objects),
    List(List),
    Dropped(Dropped),
}
