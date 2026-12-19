use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Painted {
    pub effect: String,
    pub time: f32,
    pub quality: Option<f32>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub origin: String,
    pub builtin: bool,
    pub manifest: Value,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Loaded {
    pub name: String,
    pub id: u32,
    pub builtin: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct List {
    pub manifests: Vec<Manifest>,
    pub loaded: Vec<Loaded>,
    pub nodes: Vec<Node>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Palette {
    pub slot: u8,
    pub stops: Vec<[f32; 4]>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub state: String,
    pub effect: Option<String>,
    pub params: Vec<f32>,
    pub palettes: Option<Vec<Palette>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Declaration {
    pub selector: String,
    pub state: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub important: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: u32,
    pub tag: Option<String>,
    pub classes: Vec<String>,
    pub value: Option<String>,
    pub source: String,
    pub effect: Option<String>,
    pub params: Option<Vec<f32>>,
    pub palettes: Option<Vec<Palette>>,
    pub animated: bool,
    pub overridden: bool,
    pub authored: Option<String>,
    pub authored_source: String,
    pub inline: Option<String>,
    pub states: Vec<State>,
    pub declarations: Vec<Declaration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<crate::reply::Bounds>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Effects {
    List(List),
    Painted(Vec<Painted>),
    Node(Box<Node>),
    Set {
        id: u32,
        value: String,
        applies: bool,
        diagnostics: Vec<String>,
    },
    Reset {
        id: u32,
        restored: bool,
        inline: Option<String>,
    },
}
