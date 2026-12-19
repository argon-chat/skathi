use super::*;
use statement::StmtState;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) const CACHE_SIZE: usize = 20;
pub(super) const MAX_SQL: usize = 64 * 1024;
thread_local! {
    static DATABASES:RefCell<HashMap<ContextId,Vec<Weak<DbState>>>>=RefCell::new(HashMap::new());
    static SCOPES:RefCell<HashMap<ContextId,sql::Scope>>=RefCell::new(HashMap::new());
}
pub(super) struct DbState {
    pub id: usize,
    pub busy: Cell<bool>,
    pub window: bool,
    pub scope: sql::Scope,
    pub options: RefCell<sql::OpenOptions>,
    pub strict: bool,
    pub safe: bool,
    pub abandoned: RefCell<Vec<(Weak<StmtState>, u64)>>,
    /// Statements whose last owner went away during a call; finalized when it ends.
    pub parked: RefCell<Vec<Rc<sql::Statement>>>,
    pub statements: RefCell<Vec<Weak<StmtState>>>,
    pub frames: RefCell<Vec<u64>>,
    pub next: Cell<u64>,
    pub callbacks: RefCell<HashMap<(String, i32), u32>>,
    cache: RefCell<VecDeque<(String, u32)>>,
    connection: RefCell<Option<Rc<Connection>>>,
}
host_state!(state, make, Rc<DbState>, DATABASE, "Database");
pub(super) fn db(g: G, obj: u64) -> Js<Rc<DbState>> {
    // SAFETY: clone the handle before any script or SQLite callback can reenter.
    unsafe { Ok(state(g, obj)?.clone()) }
}
impl DbState {
    pub fn conn(&self, g: G) -> Js<Rc<Connection>> {
        if let Some(conn) = self.connection.borrow().clone() {
            return Ok(conn);
        }
        // SAFETY: invoked from a JS entry point on the owning thread.
        unsafe { type_error(g, "The database is closed") }
    }
    fn close(&self) -> Result<(), sql::Error> {
        guard::quiet(|| {
            for st in self
                .statements
                .take()
                .into_iter()
                .filter_map(|s| s.upgrade())
            {
                st.finalize()
            }
            drop(self.parked.take());
        });
        self.cache.borrow_mut().clear();
        self.frames.borrow_mut().clear();
        if let Some(conn) = self.connection.take().and_then(Rc::into_inner) {
            conn.close()?
        }
        Ok(())
    }
}
pub(super) fn forget(id: ContextId) {
    pool::forget(id);
    let states = DATABASES
        .with_borrow_mut(|dbs| dbs.remove(&id))
        .unwrap_or_default();
    for db in states.into_iter().filter_map(|w| w.upgrade()) {
        let _ = db.close();
    }
    SCOPES.with_borrow_mut(|s| s.remove(&id));
}
pub(super) fn forget_context(g: G, id: ContextId) {
    guard::forget(g);
    forget(id)
}

pub(super) unsafe fn install(g: G, module: u64, profile: Profile) {
    // SAFETY: the module and its constructors are private to the locked context.
    unsafe {
        let c = class(
            g,
            &ClassSpec {
                name: "Database",
                arity: 0,
                construct: Some(open),
                parent_proto: 0,
                methods: &[
                    ("prepare", 1, prepare),
                    ("query", 1, query),
                    ("run", 1, run),
                    ("exec", 1, run),
                    ("transaction", 1, transaction::transaction),
                    ("begin", 0, transaction::begin),
                    ("function", 2, functions::function),
                    ("aggregate", 2, functions::aggregate),
                    ("serialize", 0, serialize),
                    ("backup", 1, pool::backup),
                    ("rekey", 1, rekey),
                    ("loadExtension", 1, unsupported),
                    ("clearQueryCache", 0, clear_cache),
                    ("close", 0, close),
                ],
                getters: &[
                    ("filename", filename),
                    ("readonly", readonly),
                    ("inTransaction", in_transaction),
                ],
                accessors: &[
                    ("onInsert", functions::insert, functions::set_insert),
                    ("onUpdate", functions::update, functions::set_update),
                    ("onDelete", functions::delete, functions::set_delete),
                ],
            },
        );
        static_fn(g, c.ctor, "deserialize", 1, deserialize);
        define(
            g,
            c.ctor,
            "MAX_QUERY_CACHE_SIZE",
            enc_i32(CACHE_SIZE as i32),
            1,
        );
        symbol_method(g, c.proto, "dispose", "dispose", dispose);
        slot_set(g, c.proto, "window", enc_bool(profile == Profile::Main));
        define(g, module, "Database", c.ctor, 0);
    }
}
std_fn!(fn open(g, args) {
    let filename = if args.arg(0).0 == UNDEF {
        String::new()
    } else {
        string(g, args.arg(0).0, "filename")?
    };
    create(g, &filename, args.arg(1).0, None)
});
std_fn!(fn deserialize(g, args) {
    let bytes = bytes_arg(g, args.arg(0).0, "database image")?.to_vec();
    create(g, "", args.arg(1).0, Some(&bytes))
});
fn create(g: G, name: &str, bag: u64, image: Option<&[u8]>) -> Js<u64> {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let owner = tasks::owner(g);
    let Config {
        scope,
        path,
        options,
        safe,
        strict,
    } = config(g, name, bag, 0)?;
    // SAFETY: constructor and returned host object belong to the current call frame.
    unsafe {
        let mut conn = Connection::open(&scope, &path, &options)
            .map_err(|e| error::throw(g, error::value(g, e, true)))?;
        if let Some(bytes) = image {
            error::result(g, conn.deserialize(bytes, options.readonly))?
        }
        error::result(g, guard::configure(g, &mut conn, path == ":memory:"))?;
        functions::hook(&mut conn, id, safe);
        let db = Rc::new(DbState {
            id,
            scope,
            window: slot_get(g, prototype(g, "Database"), "window") == TRUE,
            strict,
            safe,
            options: RefCell::new(options),
            connection: RefCell::new(Some(Rc::new(conn))),
            busy: Cell::new(false),
            abandoned: RefCell::default(),
            parked: RefCell::default(),
            statements: RefCell::default(),
            frames: RefCell::default(),
            next: Cell::new(0),
            cache: RefCell::default(),
            callbacks: RefCell::default(),
        });
        DATABASES.with_borrow_mut(|map| {
            let list = map.entry(owner).or_default();
            list.retain(|d| d.strong_count() > 0);
            list.push(Rc::downgrade(&db));
        });
        let obj = make(g, db);
        for name in ["sqlCache", "sqlCallbacks", "sqlGroups"] {
            slot_set(g, obj, name, new_array(g))
        }
        Ok(obj)
    }
}
pub(super) struct Config {
    pub scope: sql::Scope,
    pub path: String,
    pub options: sql::OpenOptions,
    pub safe: bool,
    pub strict: bool,
}
pub(super) fn config(g: G, name: &str, bag: u64, default_timeout: i32) -> Js<Config> {
    let owner = tasks::owner(g);
    let scope = SCOPES.with_borrow_mut(|m| {
        m.entry(owner)
            .or_insert_with(|| {
                scope::scope(fs::access::Grants {
                    isolate: crate::permissions::of(owner),
                    ..fs::access::Grants::current()
                })
            })
            .clone()
    });
    let readonly = bind::flag(g, bag, "readonly", false)?;
    let strict = bind::flag(g, bag, "strict", true)?;
    let safe = bind::flag(g, bag, "safeIntegers", false)?;
    let create = bind::flag(g, bag, "create", !readonly)?;
    // SAFETY: options, constructor and returned host object belong to the current call frame.
    unsafe {
        if readonly && create {
            return type_error(g, "Choose readonly or create, not both");
        }
        let timeout = try_option(g, bag, "busyTimeout")?;
        let busy_timeout = if timeout == UNDEF {
            default_timeout
        } else {
            let Ok(n) = i32::try_from(count(g, timeout, "busyTimeout")?) else {
                return range_error(g, "busyTimeout exceeds 2147483647 ms");
            };
            n
        };
        let key = try_option(g, bag, "key")?;
        let key = if key == UNDEF {
            None
        } else {
            Some(bind::key(g, key)?)
        };
        let mut options = sql::OpenOptions {
            readonly,
            create,
            busy_timeout,
            key,
            ..Default::default()
        };
        let path = scope::path(g, name, &mut options)?;
        Ok(Config {
            scope,
            path,
            options,
            safe,
            strict,
        })
    }
}
macro_rules! getter{
    ($name:ident,$g:ident,$conn:ident,$body:expr)=>{
        std_fn!(fn $name($g, args) {
            let obj = args.this().0;
            let db = db($g, obj)?;
            let _guard = db.enter($g, obj)?;
            let $conn = db.conn($g)?;
            Ok($body)
        });
    };
}
getter!(filename, g, c, js_string(g, &c.filename()));
getter!(readonly, g, c, enc_bool(c.readonly()));
getter!(in_transaction, g, c, enc_bool(c.in_transaction()));

fn compile(g: G, obj: u64, sql: String, cached: bool) -> Js<u64> {
    let db = db(g, obj)?;
    let _guard = db.enter(g, obj)?;
    let conn = db.conn(g)?;
    let cache = cached && sql.len() <= MAX_SQL;
    // SAFETY: the database owns the cache array. Each occupied slot roots its JS statement.
    unsafe {
        let array = slot_get(g, obj, "sqlCache");
        let mut slot = None;
        if cache {
            let hit = {
                let mut entries = db.cache.borrow_mut();
                entries
                    .iter()
                    .position(|(key, _)| key == &sql)
                    .and_then(|i| entries.remove(i))
            };
            if let Some((key, i)) = hit {
                let stmt = get_i(g, array, i);
                if !statement::state(g, stmt)?.finalized() {
                    db.cache.borrow_mut().push_back((key, i));
                    return Ok(stmt);
                }
                slot = Some(i);
            }
        }
        let raw = error::result(g, conn.prepare(&sql))?;
        let stmt = statement::create(g, obj, db.clone(), raw, sql.clone());
        if cache {
            let mut entries = db.cache.borrow_mut();
            let index = slot.unwrap_or_else(|| {
                if entries.len() == CACHE_SIZE {
                    entries.pop_front().unwrap().1
                } else {
                    (0..CACHE_SIZE as u32)
                        .find(|i| entries.iter().all(|(_, used)| used != i))
                        .unwrap()
                }
            });
            entries.push_back((sql, index));
            drop(entries);
            glue::rjs_define_index(g, array, index, stmt);
        }
        Ok(stmt)
    }
}
std_fn!(fn query(g, args) {
    compile(g, args.this().0, string(g, args.arg(0).0, "SQL")?, true)
});
std_fn!(fn prepare(g, args) {
    compile(g, args.this().0, string(g, args.arg(0).0, "SQL")?, false)
});
std_fn!(fn clear_cache(g, args) {
    let obj = args.this().0;
    let db = db(g, obj)?;
    let _guard = db.enter(g, obj)?;
    db.conn(g)?;
    db.cache.borrow_mut().clear();
    slot_set(g, obj, "sqlCache", new_array(g));
    Ok(UNDEF)
});
std_fn!(fn run(g, args) {
    let obj = args.this().0;
    let db = db(g, obj)?;
    let _guard = db.enter(g, obj)?;
    let conn = db.conn(g)?;
    let sql = string(g, args.arg(0).0, "SQL")?;
    let start = Instant::now();
    if args.argc() > 1 {
        let st = error::result(g, conn.prepare(&sql))?;
        bind::apply(g, &st, &args, 1, db.strict)?;
        while error::executed(g, obj, st.step())? {}
    } else {
        error::executed(g, obj, conn.exec(&sql))?
    }
    db.advise(g, &sql, start);
    bind::changes(g, &conn, db.safe)
});
std_fn!(fn serialize(g, args) {
    let obj = args.this().0;
    let db = db(g, obj)?;
    let _guard = db.enter(g, obj)?;
    let schema = if args.arg(0).0 == UNDEF {
        "main".into()
    } else {
        string(g, args.arg(0).0, "schema")?
    };
    bind::js(
        g,
        Value::Blob(error::result(g, db.conn(g)?.serialize(&schema))?),
        false,
    )
});
std_fn!(fn rekey(g, args) {
    let obj = args.this().0;
    let db = db(g, obj)?;
    let _guard = db.enter(g, obj)?;
    let conn = db.conn(g)?;
    if conn.in_transaction() {
        return type_error(g, "End the transaction before calling rekey");
    }
    let key = if args.arg(0).0 == NULL {
        None
    } else {
        Some(bind::key(g, args.arg(0).0)?)
    };
    error::result(g, conn.rekey(key.as_ref()))?;
    db.options.borrow_mut().key = key;
    Ok(UNDEF)
});
fn shutdown(g: G, obj: u64, throw: bool) -> Js<u64> {
    let db = db(g, obj)?;
    let _guard = db.enter(g, obj)?;
    let result = db.close();
    // SAFETY: no remaining statement can call back into this database.
    unsafe {
        for slot in [
            "sqlCache",
            "sqlCallbacks",
            "sqlGroups",
            "onInsert",
            "onUpdate",
            "onDelete",
        ] {
            slot_set(g, obj, slot, UNDEF)
        }
    }
    if throw {
        error::result(g, result)?
    }
    Ok(UNDEF)
}
std_fn!(fn close(g, args) {
    shutdown(g, args.this().0, to_bool(g, args.arg(0).0))
});
std_fn!(fn dispose(g, args) {
    shutdown(g, args.this().0, true)
});
