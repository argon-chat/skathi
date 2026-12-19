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

thread_local! {
    static EDITS:std::cell::RefCell<std::collections::BTreeMap<u64,(u64,super::Destination)>>=const{std::cell::RefCell::new(std::collections::BTreeMap::new())};
}

sk_runtime::host_fn!(pub(super) fn result(g,args){
    let id=args.arg(0).as_number().unwrap_or_default() as u64;
    let message=unsafe{sk_runtime::redjs::webapi::util::read_string(g,args.arg(1).0)}.unwrap_or_default();
    if let Some((generation,reply))=EDITS.with(|q|q.borrow_mut().remove(&id)){
        reply.send(if generation!=super::ACCEPT_GEN.load(super::Ordering::SeqCst){super::err("Session ended")}else if message.is_empty(){super::ok(true)}else{super::err(message)});
    }
    sk_runtime::redjs::api::Value::undefined().0
});

pub(super) fn cancel() {
    for (_, reply) in EDITS.with(|q| q.take()).into_values() {
        reply.send(super::err("Session ended"))
    }
}

pub(super) fn edit(args: super::request::IndexedEdit, reply: super::Destination, generation: u64) {
    static NEXT: super::AtomicU64 = super::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, super::Ordering::Relaxed);
    let script = format!(
        r#"((id,{{op,database,store,key,value}})=>{{
      const done = message=>__sk_idb_result(id,String(message||""));
      try {{
        if (!["set","remove"].includes(op)) throw Error("Use set or remove.");
        const primary=JSON.parse(key), replacement=op==="set"?JSON.parse(value):null;
        let expired=false;
        const timer=setTimeout(()=>{{expired=true;done("Open timed out. Close blocking transactions and retry.")}},10000);
        const open=indexedDB.open(database);
        open.onupgradeneeded=()=>open.transaction.abort();
        open.onerror=()=>{{clearTimeout(timer);done(open.error)}};
        open.onsuccess=()=>{{
          clearTimeout(timer);
          const db=open.result;
          if(expired){{db.close();return}}
          try {{
            const tx=db.transaction(store,"readwrite"), cursor=tx.objectStore(store).openCursor(IDBKeyRange.only(primary));
            let why;
            tx.onabort=()=>done(why||tx.error||"Transaction aborted. Refresh the store.");
            tx.oncomplete=()=>done("");
            cursor.onsuccess=()=>{{
              try {{
                if (!cursor.result) throw Error("Record disappeared. Refresh the store.");
                if(op==="set") cursor.result.update(replacement);
                else cursor.result.delete();
              }} catch(e) {{why=e;tx.abort()}}
            }};
          }}catch(e){{done(e)}}finally{{db.close()}}
        }};
      }}catch(e){{done(e)}}
    }})({id},{})"#,
        super::proto::to_wire(&args)
    );
    EDITS.with(|q| q.borrow_mut().insert(id, (generation, reply)));
    if let Err(e) = super::JsRuntime::with(|rt| rt.eval(&script, "sk://devtools-idb.js"))
        && let Some((_, reply)) = EDITS.with(|q| q.borrow_mut().remove(&id))
    {
        reply.send(super::err(e.header))
    }
}
