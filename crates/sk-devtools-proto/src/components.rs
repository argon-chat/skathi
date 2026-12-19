use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Component {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// The component's root elements, as node ids.
    #[serde(default)]
    pub roots: Vec<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Components {
    /// `vue`, `svelte`, or absent before an app has mounted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framework: Option<String>,
    pub components: Vec<Component>,
    /// A Pinia instance is installed.
    #[serde(default)]
    pub pinia: bool,
}

/// One inspected value, shaped for display: no raw JSON reaches the inspector.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Value {
    /// `string`, `number`, `boolean`, `null`, `undefined`, `bigint`, `symbol`, `function`,
    /// `object`, `array`, `map`, `set`, `date`, `regexp`, `element`, `store` or `other`.
    pub kind: String,
    pub preview: String,
    /// A primitive the inspector may replace.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub editable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<Entry>>,
    /// More entries exist than `entries` holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub key: String,
    pub value: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    /// `props`, `setup`, `data`, `computed`, `refs`, `attrs`, `state` or `getters`.
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub editable: bool,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Emitted {
    pub event: String,
    pub args: Vec<Value>,
    /// Milliseconds since the app started.
    pub at: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    pub id: u64,
    pub name: String,
    pub framework: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub sections: Vec<Section>,
    /// Ids of the Pinia stores the component's setup holds.
    #[serde(default)]
    pub stores: Vec<String>,
    #[serde(default)]
    pub events: Vec<Emitted>,
    /// What the runtime cannot see for this framework.
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    pub id: String,
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stores {
    pub pinia: bool,
    pub stores: Vec<Store>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Owner {
    pub node: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Reply {
    Detail(Detail),
    Stores(Stores),
    Owner(Owner),
    Tree(Components),
    Edited { edited: bool },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_keep_their_shape_through_the_untagged_enum() {
        for text in [
            r#"{"framework":"vue","components":[{"id":1,"name":"App","roots":[4]}],"pinia":true}"#,
            r#"{"pinia":true,"stores":[{"id":"cart","sections":[]}]}"#,
            r#"{"node":4,"component":1}"#,
            r#"{"id":1,"name":"App","framework":"vue","sections":[],"stores":[],"events":[],"notes":[]}"#,
            r#"{"edited":true}"#,
        ] {
            let reply: Reply = serde_json::from_str(text).unwrap();
            let back: serde_json::Value =
                serde_json::from_str(&serde_json::to_string(&reply).unwrap()).unwrap();
            assert_eq!(
                back,
                serde_json::from_str::<serde_json::Value>(text).unwrap()
            );
        }
    }
}
