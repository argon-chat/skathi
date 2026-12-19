//! Authenticated inspector reads go directly to the live IDB server. This
//! module runs off the VM thread and never opens/upgrades a JS database.
use sk_devtools_proto::{indexeddb as wire, request::IndexedDb};

#[cfg(feature = "indexeddb")]
mod enabled {
    use super::*;
    use sk_runtime::redjs::webapi::indexeddb::{
        inspection::{self, Preview, Query, Response},
        keypath::KeyPath,
    };
    fn text(input: Option<&str>, key: &str, required: bool) -> Result<String, String> {
        let value = input.unwrap_or("");
        if required && value.is_empty() {
            return Err(format!("indexeddb requires {key}"));
        }
        if value.len() > 4096 {
            return Err(format!("indexeddb {key} exceeds 4096 bytes"));
        }
        Ok(value.to_owned())
    }
    fn path(path: &KeyPath) -> wire::KeyPath {
        match path {
            KeyPath::String(p) => wire::KeyPath::String(String::from_utf16_lossy(p)),
            KeyPath::List(paths) => {
                wire::KeyPath::List(paths.iter().map(|p| String::from_utf16_lossy(p)).collect())
            }
        }
    }
    fn preview(v: Preview) -> wire::Preview {
        wire::Preview {
            r#type: v.kind.into(),
            preview: v.preview,
            truncated: v.truncated,
            children: v
                .children
                .into_iter()
                .map(|c| wire::Child {
                    name: c.name,
                    value: preview(c.value),
                })
                .collect(),
            size: v.size.map(|n| n as f64),
            mime: v.mime,
            name: v.name,
            r#ref: v.reference.map(|n| n as f64),
            object_id: v.object_id.map(|n| n as f64),
        }
    }

    pub(super) fn command(request: &IndexedDb) -> Result<wire::Reply, String> {
        let operation = request.op.as_deref().unwrap_or("list");
        if operation == "list" && !sk_runtime::redjs::webapi::indexeddb::server::started() {
            return Ok(wire::Reply::List {
                available: false,
                backend: "IndexedDB has not been initialized by the application".into(),
                databases: vec![],
                truncated: Some(false),
            });
        }
        let query = match operation {
            "list" => Query::List,
            "schema" => Query::Schema {
                database: text(request.database.as_deref(), "database", true)?
                    .encode_utf16()
                    .collect(),
            },
            "records" => {
                let limit = request.limit.unwrap_or(50.0);
                if !limit.is_finite() || limit.fract() != 0.0 || !(1.0..=100.0).contains(&limit) {
                    return Err("indexeddb limit must be between 1 and 100".into());
                }
                let search = text(request.search.as_deref(), "search", false)?;
                if search.chars().count() > 256 {
                    return Err("indexeddb search exceeds 256 characters".into());
                }
                let after = request
                    .after
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .map(inspection::unhex)
                    .transpose()?;
                Query::Records {
                    database: text(request.database.as_deref(), "database", true)?
                        .encode_utf16()
                        .collect(),
                    store: text(request.store.as_deref(), "store", true)?,
                    index: Some(text(request.index.as_deref(), "index", false)?)
                        .filter(|value| !value.is_empty()),
                    after,
                    limit: limit as usize,
                    search,
                }
            }
            _ => return Err("indexeddb is read-only: op must be list, schema, or records".into()),
        };
        let response = inspection::inspect(query)?
            .recv_timeout(std::time::Duration::from_secs(2))
            .map_err(|_| {
                "IndexedDB inspection timed out; the application transaction is left untouched"
                    .to_owned()
            })??;
        Ok(match response {
            Response::List {
                available,
                backend,
                databases,
                truncated,
            } => wire::Reply::List {
                available,
                backend: backend.into(),
                databases: databases
                    .into_iter()
                    .map(|db| wire::Database {
                        name: db.name,
                        version: db.version as f64,
                    })
                    .collect(),
                truncated: Some(truncated),
            },
            Response::Schema {
                database,
                version,
                stores,
                truncated,
            } => wire::Reply::Schema {
                available: true,
                database,
                version: version as f64,
                stores: stores
                    .into_iter()
                    .map(|s| wire::Store {
                        name: s.name,
                        key_path: s.key_path.as_ref().map(path),
                        auto_increment: s.auto_increment,
                        count: s.count as f64,
                        indexes: s
                            .indexes
                            .into_iter()
                            .map(|i| wire::Index {
                                name: i.name,
                                key_path: path(&i.key_path),
                                unique: i.unique,
                                multi_entry: i.multi_entry,
                                count: i.count as f64,
                            })
                            .collect(),
                    })
                    .collect(),
                truncated,
            },
            Response::Records {
                records,
                next_cursor,
                has_more,
                scanned,
                truncated,
            } => wire::Reply::Records {
                available: true,
                records: records
                    .into_iter()
                    .map(|r| wire::Record {
                        key: preview(r.key),
                        primary_key: preview(r.primary_key),
                        value: preview(r.value),
                        encoded_bytes: r.encoded_bytes as f64,
                    })
                    .collect(),
                next_cursor: next_cursor.map(|c| inspection::hex(&c)),
                has_more,
                scanned: scanned as f64,
                truncated,
                search_scope:
                    "Key and bounded structured-clone preview; Blob bodies are not searched".into(),
            },
        })
    }
}

/// Does not access JSC; invoke on the authenticated listener thread.
pub(super) fn command(request: &IndexedDb) -> Result<wire::Reply, String> {
    #[cfg(feature = "indexeddb")]
    {
        enabled::command(request)
    }
    #[cfg(not(feature = "indexeddb"))]
    {
        let _ = request;
        Ok(wire::Reply::List {
            available: false,
            backend: "IndexedDB is not enabled in this build".into(),
            databases: Vec::new(),
            truncated: None,
        })
    }
}
