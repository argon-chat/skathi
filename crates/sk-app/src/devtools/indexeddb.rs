//! Reads go directly to the live IDB server. Edits use a readwrite cursor on the VM thread.
use super::native::Scope;
use crate::js::{Result as JsResult, Value};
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

thread_local! {
    static EDITS: std::cell::RefCell<std::collections::BTreeMap<u64, (u64, super::Destination)>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

fn finish(id: u64, result: Result<(), String>) {
    if let Some((generation, reply)) = EDITS.with(|q| q.borrow_mut().remove(&id)) {
        reply.send(
            if generation != super::ACCEPT_GEN.load(super::Ordering::SeqCst) {
                super::err("Session ended")
            } else {
                result.map_or_else(super::err, |()| super::ok(true))
            },
        );
    }
}

pub(super) fn cancel() {
    for (_, reply) in EDITS.with(|q| q.take()).into_values() {
        reply.send(super::err("Session ended"))
    }
}

fn transaction(
    js: &Scope,
    id: u64,
    db: Value,
    open: Value,
    store: &str,
    replace: bool,
) -> JsResult<()> {
    let key = js.slot(open, "key");
    let range = js.builtin("IDBKeyRange", "only", &[key])?;
    let name = js.str(store);
    let tx = js.call(db, "transaction", &[name, js.str("readwrite")])?;
    js.set(
        tx,
        "onabort",
        js.callback("abort", 1, move |js, args| {
            let tx = args.this();
            let mut why = js.text(js.slot(tx, "why"));
            if why.is_empty() {
                why = js.field(tx, "error")
            }
            if why.is_empty() {
                why = "Transaction aborted. Refresh the store.".into()
            }
            finish(id, Err(why));
            Ok(Value::undefined())
        }),
    )?;
    js.set(
        tx,
        "oncomplete",
        js.callback("complete", 1, move |_, _| {
            finish(id, Ok(()));
            Ok(Value::undefined())
        }),
    )?;
    let object = js.call(tx, "objectStore", &[name])?;
    let request = js.call(object, "openCursor", &[range])?;
    js.attach(request, "replacement", js.slot(open, "replacement"));
    js.attach(request, "transaction", tx);
    js.set(
        request,
        "onsuccess",
        js.callback("cursor", 1, move |js, args| {
            let request = args.this();
            let tx = js.slot(request, "transaction");
            let cursor = js.get(request, "result");
            let result = if cursor.is_null() || cursor.is_undefined() {
                Err("Record disappeared. Refresh the store.".to_string())
            } else if replace {
                js.call(cursor, "update", &[js.slot(request, "replacement")])
                    .map_err(|e| js.error(e))
            } else {
                js.call(cursor, "delete", &[]).map_err(|e| js.error(e))
            };
            if let Err(why) = result {
                js.attach(tx, "why", js.str(&why));
                if js.call(tx, "abort", &[]).is_err() {
                    finish(id, Err(why))
                }
            }
            Ok(Value::undefined())
        }),
    )
}

fn start(js: &Scope, id: u64, args: super::request::IndexedEdit) -> Result<(), String> {
    let replace = match args.op.as_deref() {
        Some("set") => true,
        Some("remove") => false,
        _ => return Err("Use set or remove.".into()),
    };
    let store = args.store.ok_or("Choose a store.")?;
    let db = args.database.ok_or("Choose a database.")?;
    let parse = |value: Option<String>| {
        js.builtin("JSON", "parse", &[js.str(&value.unwrap_or_default())])
            .map_err(|e| js.error(e))
    };
    let key = parse(args.key)?;
    let value = if replace {
        parse(args.value)?
    } else {
        Value::undefined()
    };
    (|| -> JsResult<()> {
        let open = js.builtin("indexedDB", "open", &[js.str(&db)])?;
        js.attach(open, "key", key);
        js.attach(open, "replacement", value);
        let timeout = js.callback("timeout", 0, move |_, _| {
            finish(
                id,
                Err("Open timed out. Close blocking transactions and retry.".into()),
            );
            Ok(Value::undefined())
        });
        let timer = js.call(js.c.global(), "setTimeout", &[timeout, Value::int32(10000)])?;
        js.attach(open, "timer", timer);
        js.set(
            open,
            "onupgradeneeded",
            js.callback("upgrade", 1, |js, args| {
                js.call(js.get(args.this(), "transaction"), "abort", &[])
            }),
        )?;
        for event in ["onerror", "onsuccess"] {
            let store = store.clone();
            js.set(
                open,
                event,
                js.callback(event, 1, move |js, args| {
                    let open = args.this();
                    let _ = js.call(js.c.global(), "clearTimeout", &[js.slot(open, "timer")]);
                    if event == "onerror" {
                        finish(id, Err(js.field(open, "error")))
                    } else {
                        let db = js.get(open, "result");
                        if EDITS.with(|q| q.borrow().contains_key(&id))
                            && let Err(e) = transaction(js, id, db, open, &store, replace)
                        {
                            finish(id, Err(js.error(e)))
                        }
                        let _ = js.call(db, "close", &[]);
                    }
                    Ok(Value::undefined())
                }),
            )?;
        }
        Ok(())
    })()
    .map_err(|e| js.error(e))
}

pub(super) fn edit(args: super::request::IndexedEdit, reply: super::Destination, generation: u64) {
    static NEXT: super::AtomicU64 = super::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, super::Ordering::Relaxed);
    EDITS.with(|q| q.borrow_mut().insert(id, (generation, reply)));
    if let Err(message) = super::JsRuntime::with(|rt| start(&Scope::new(rt.ctx()), id, args)) {
        finish(id, Err(message))
    }
}
