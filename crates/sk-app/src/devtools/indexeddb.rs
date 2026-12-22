//! Reads go directly to the live IDB server. Edits are IndexedDB requests on the VM thread.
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

enum Done {
    Reply(super::Destination),
    /// A database of a `clear-data` job.
    Database(u64, String),
}

/// What became of the database an edit was for.
pub(super) enum Database {
    Kept,
    Deleted,
}

impl Done {
    fn call(self, result: Result<Database, String>) {
        match self {
            Self::Reply(reply) => {
                reply.send(result.map_or_else(super::err, |_| super::ok(true)));
            }
            Self::Database(job, name) => super::site_data::settle(job, Some(name), result),
        }
    }
}

thread_local! {
    static EDITS: std::cell::RefCell<std::collections::BTreeMap<u64, (u64, Done)>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

fn begin(generation: u64, done: Done) -> u64 {
    static NEXT: super::AtomicU64 = super::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, super::Ordering::Relaxed);
    EDITS.with(|q| q.borrow_mut().insert(id, (generation, done)));
    id
}

fn finish(id: u64, result: Result<Database, String>) {
    if let Some((generation, done)) = EDITS.with(|q| q.borrow_mut().remove(&id)) {
        done.call(
            if generation != super::ACCEPT_GEN.load(super::Ordering::SeqCst) {
                Err("Session ended".into())
            } else {
                result
            },
        );
    }
}

pub(super) fn cancel() {
    for (_, done) in EDITS.with(|q| q.take()).into_values() {
        done.call(Err("Session ended".into()))
    }
}

#[derive(Clone)]
enum Edit {
    Set(String),
    Remove(String),
    Clear(String),
    /// Empties every store, then deletes the database unless the app uses it.
    Wipe(String),
}

fn transaction(js: &Scope, id: u64, db: Value, open: Value, edit: &Edit) -> JsResult<()> {
    let stores = match edit {
        Edit::Set(store) | Edit::Remove(store) | Edit::Clear(store) => js.str(store),
        Edit::Wipe(_) => js.get(db, "objectStoreNames"),
    };
    // Before the transaction, so that a key that is not one throws without an empty transaction.
    let range = match edit {
        Edit::Set(_) | Edit::Remove(_) => {
            js.builtin("IDBKeyRange", "only", &[js.slot(open, "key")])?
        }
        _ => Value::undefined(),
    };
    let tx = js.call(db, "transaction", &[stores, js.str("readwrite")])?;
    // It may wait for a transaction of the app that never ends.
    arm(js, id, tx, true)?;
    js.set(
        tx,
        "onabort",
        js.callback("abort", 1, move |js, args| {
            let tx = args.this();
            disarm(js, tx);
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
    let wiped = match edit {
        Edit::Wipe(name) => Some(name.clone()),
        _ => None,
    };
    js.set(
        tx,
        "oncomplete",
        js.callback("complete", 1, move |js, args| {
            disarm(js, args.this());
            match &wiped {
                Some(name) => finish(id, delete_unused(js, name)),
                None => finish(id, Ok(Database::Kept)),
            }
            Ok(Value::undefined())
        }),
    )?;
    let replace = match edit {
        Edit::Set(_) => true,
        Edit::Remove(_) => false,
        Edit::Clear(_) => {
            let object = js.call(tx, "objectStore", &[stores])?;
            return js.call(object, "clear", &[]).map(drop);
        }
        Edit::Wipe(_) => {
            for i in 0..length(js, stores) {
                let object = js.call(tx, "objectStore", &[js.index(stores, i)])?;
                js.call(object, "clear", &[])?;
            }
            return Ok(());
        }
    };
    let object = js.call(tx, "objectStore", &[stores])?;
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

fn length(js: &Scope, list: Value) -> u32 {
    js.field(list, "length").parse().unwrap_or(0)
}

/// Fails the edit, aborting `target` if it is a transaction, unless [`disarm`] is called within ten
/// seconds.
fn arm(js: &Scope, id: u64, target: Value, transaction: bool) -> JsResult<()> {
    let timeout = js.callback("timeout", 1, move |js, args| {
        finish(
            id,
            Err("Timed out. Close blocking transactions and retry.".into()),
        );
        if transaction {
            let _ = js.call(args.arg(0), "abort", &[]);
        }
        Ok(Value::undefined())
    });
    let timer = js.call(
        js.c.global(),
        "setTimeout",
        &[timeout, Value::int32(10000), target],
    )?;
    js.attach(target, "timer", timer);
    Ok(())
}

fn disarm(js: &Scope, target: Value) {
    let _ = js.call(js.c.global(), "clearTimeout", &[js.slot(target, "timer")]);
}

/// Unlike `deleteDatabase`, leaves nothing queued that would delete what the app stores later or hold
/// back its next open.
#[cfg(feature = "indexeddb")]
fn delete_unused(js: &Scope, name: &str) -> Result<Database, String> {
    use sk_runtime::redjs::webapi::indexeddb::server;
    let units: Vec<u16> = name.encode_utf16().collect();
    // SAFETY: the scope's context is live and this is its thread.
    let deleted = unsafe { server::delete_unused(js.c.raw(), &units) }
        .recv_timeout(std::time::Duration::from_secs(2))
        .map_err(|_| "Emptied, but deleting it timed out.")??;
    Ok(if deleted {
        Database::Deleted
    } else {
        Database::Kept
    })
}

#[cfg(not(feature = "indexeddb"))]
fn delete_unused(_: &Scope, _: &str) -> Result<Database, String> {
    Err("IndexedDB is not enabled in this build".into())
}

fn delete(js: &Scope, id: u64, name: &str) {
    let requested = (|| -> JsResult<()> {
        let request = js.builtin("indexedDB", "deleteDatabase", &[js.str(name)])?;
        arm(js, id, request, false)?;
        for event in ["onsuccess", "onerror", "onblocked"] {
            js.set(
                request,
                event,
                js.callback(event, 1, move |js, args| {
                    let request = args.this();
                    disarm(js, request);
                    finish(
                        id,
                        match event {
                            "onsuccess" => Ok(Database::Deleted),
                            "onerror" => Err(js.field(request, "error")),
                            _ => Err(
                                "The app keeps this database open. The delete waits until the app closes it, and opening it waits for the delete.".into(),
                            ),
                        },
                    );
                    Ok(Value::undefined())
                }),
            )?;
        }
        Ok(())
    })();
    if let Err(e) = requested {
        finish(id, Err(js.error(e)))
    }
}

fn open(js: &Scope, id: u64, db: &str, edit: Edit, key: Value, value: Value) -> JsResult<()> {
    let open = js.builtin("indexedDB", "open", &[js.str(db)])?;
    js.attach(open, "key", key);
    js.attach(open, "replacement", value);
    arm(js, id, open, false)?;
    js.set(
        open,
        "onupgradeneeded",
        js.callback("upgrade", 1, |js, args| {
            js.call(js.get(args.this(), "transaction"), "abort", &[])
        }),
    )?;
    for event in ["onerror", "onsuccess"] {
        let edit = edit.clone();
        js.set(
            open,
            event,
            js.callback(event, 1, move |js, args| {
                let open = args.this();
                disarm(js, open);
                if event == "onerror" {
                    finish(id, Err(js.field(open, "error")));
                    return Ok(Value::undefined());
                }
                let db = js.get(open, "result");
                let wanted = EDITS.with(|q| q.borrow().contains_key(&id));
                match &edit {
                    Edit::Wipe(name)
                        if wanted && length(js, js.get(db, "objectStoreNames")) == 0 =>
                    {
                        let _ = js.call(db, "close", &[]);
                        finish(id, delete_unused(js, name));
                    }
                    _ => {
                        if wanted && let Err(e) = transaction(js, id, db, open, &edit) {
                            finish(id, Err(js.error(e)))
                        }
                        let _ = js.call(db, "close", &[]);
                    }
                }
                Ok(Value::undefined())
            }),
        )?;
    }
    Ok(())
}

/// A key as JSON, where `{"date": ms}` and `{"binary": hex}` stand for the kinds JSON lacks.
fn key(js: &Scope, value: &serde_json::Value) -> JsResult<Value> {
    if let Some(items) = value.as_array() {
        let items = items
            .iter()
            .map(|item| key(js, item))
            .collect::<JsResult<Vec<_>>>()?;
        return js.builtin("Array", "of", &items);
    }
    let class = |name: &str| js.read(js.c.global(), name);
    if let Some(ms) = value["date"].as_f64() {
        return js
            .c
            .construct(class("Date")?, &[Value::number(ms)])
            .map(|date| js.keep(date));
    }
    if let Some(bytes) = value["binary"].as_str().and_then(unhex) {
        let list = js.builtin("JSON", "parse", &[js.str(&format!("{bytes:?}"))])?;
        return js.builtin("Uint8Array", "from", &[list]);
    }
    js.builtin("JSON", "parse", &[js.str(&value.to_string())])
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

fn start(js: &Scope, id: u64, args: super::request::IndexedEdit) -> Result<(), String> {
    let db = args.database.ok_or("Choose a database.")?;
    let store = |store: Option<String>| store.ok_or("Choose a store.");
    let edit = match args.op.as_deref() {
        Some("set") => Edit::Set(store(args.store)?),
        Some("remove") => Edit::Remove(store(args.store)?),
        Some("clear") => Edit::Clear(store(args.store)?),
        Some("delete") => {
            delete(js, id, &db);
            return Ok(());
        }
        _ => return Err("Use set, remove, clear or delete.".into()),
    };
    let mut at = Value::undefined();
    let mut value = Value::undefined();
    if matches!(edit, Edit::Set(_) | Edit::Remove(_)) {
        let parsed = serde_json::from_str(&args.key.unwrap_or_default())
            .map_err(|e| format!("The key is not JSON: {e}"))?;
        at = key(js, &parsed).map_err(|e| js.error(e))?;
    }
    if matches!(edit, Edit::Set(_)) {
        value = js
            .builtin("JSON", "parse", &[js.str(&args.value.unwrap_or_default())])
            .map_err(|e| js.error(e))?;
    }
    open(js, id, &db, edit, at, value).map_err(|e| js.error(e))
}

pub(super) fn edit(args: super::request::IndexedEdit, reply: super::Destination, generation: u64) {
    let id = begin(generation, Done::Reply(reply));
    if let Err(message) = super::JsRuntime::with(|rt| start(&Scope::new(rt.ctx()), id, args)) {
        finish(id, Err(message))
    }
}

/// Deletes every database, or empties the ones in use, settling `job` for the listing and for each.
pub(super) fn wipe(job: u64, generation: u64) -> Result<(), String> {
    if !cfg!(feature = "indexeddb") {
        return Err("IndexedDB is not enabled in this build".into());
    }
    super::JsRuntime::with(|rt| {
        let js = Scope::new(rt.ctx());
        (|| -> JsResult<()> {
            let listing = js.builtin("indexedDB", "databases", &[])?;
            let listed = js.callback("listed", 1, move |js, args| {
                let list = args.arg(0);
                for i in 0..length(js, list) {
                    if !super::site_data::expect(job) {
                        break;
                    }
                    let name = js.field(js.index(list, i), "name");
                    let id = begin(generation, Done::Database(job, name.clone()));
                    let edit = Edit::Wipe(name.clone());
                    let none = Value::undefined();
                    if let Err(e) = open(js, id, &name, edit, none, none) {
                        finish(id, Err(js.error(e)))
                    }
                }
                super::site_data::settle(job, None, Ok(Database::Kept));
                Ok(Value::undefined())
            });
            let failed = js.callback("unlisted", 1, move |js, args| {
                super::site_data::settle(job, None, Err(js.text(args.arg(0))));
                Ok(Value::undefined())
            });
            js.call(listing, "then", &[listed, failed]).map(drop)
        })()
        .map_err(|e| js.error(e))
    })
}
