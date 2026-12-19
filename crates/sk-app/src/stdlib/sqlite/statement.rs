use super::*;

pub(super) struct StmtState {
    db: Rc<DbState>,
    raw: RefCell<Option<Rc<sql::Statement>>>,
    sql: String,
    pub safe: Cell<bool>,
    pub shape: RefCell<rows::Shape>,
    types: RefCell<Option<Vec<i32>>>,
    pub generation: Cell<u64>,
}
impl StmtState {
    pub fn finalized(&self) -> bool {
        self.raw.borrow().is_none()
    }
    pub fn finalize(&self) {
        self.generation.set(self.generation.get() + 1);
        drop(self.raw.take());
    }
    fn raw(&self, g: G) -> Js<Rc<sql::Statement>> {
        if let Some(raw) = self.raw.borrow().clone() {
            return Ok(raw);
        }
        // SAFETY: this method is only called by its locked JS context.
        unsafe { type_error(g, "This SQLite statement is finalized") }
    }
    fn step(&self, g: G, db_obj: u64, raw: &sql::Statement) -> Js<bool> {
        let row = error::executed(g, db_obj, raw.step())?;
        if row {
            let mut types = self.types.borrow_mut();
            let types = types.get_or_insert_with(Vec::new);
            types.clear();
            types.extend((0..raw.column_count()).map(|i| raw.column_type(i)));
        }
        Ok(row)
    }
    pub fn reset_cursor(&self, generation: u64) {
        if generation == self.generation.get()
            && let Some(s) = self.raw.borrow().clone()
        {
            s.reset()
        }
    }
}
impl Drop for StmtState {
    fn drop(&mut self) {
        let Some(raw) = self.raw.take() else {
            return;
        };
        if self.db.busy.get() {
            self.db.parked.borrow_mut().push(raw)
        } else {
            guard::quiet(|| drop(raw))
        }
    }
}
struct TimedCall<'a>(G, &'a StmtState, Instant);
impl Drop for TimedCall<'_> {
    fn drop(&mut self) {
        self.1.db.advise(self.0, &self.1.sql, self.2)
    }
}
host_state!(handle, make, Rc<StmtState>, STATEMENT, "Statement");
pub(super) fn state(g: G, obj: u64) -> Js<Rc<StmtState>> {
    // SAFETY: release the host data borrow before any nested call.
    unsafe { Ok(handle(g, obj)?.clone()) }
}
pub(super) fn create(g: G, db_obj: u64, db: Rc<DbState>, raw: sql::Statement, sql: String) -> u64 {
    let st = Rc::new(StmtState {
        safe: Cell::new(db.safe),
        db: db.clone(),
        raw: RefCell::new(Some(Rc::new(raw))),
        sql,
        shape: RefCell::default(),
        types: RefCell::default(),
        generation: Cell::new(0),
    });
    {
        let mut statements = db.statements.borrow_mut();
        if statements.len() == statements.capacity() {
            statements.retain(|s| s.strong_count() > 0)
        }
        statements.push(Rc::downgrade(&st));
    }
    // SAFETY: the private reference keeps callbacks and database alive as long as this statement.
    unsafe {
        let obj = make(g, st);
        slot_set(g, obj, "database", db_obj);
        obj
    }
}
pub(super) unsafe fn install(g: G, module: u64) {
    // SAFETY: install unpublished classes into the current context.
    unsafe {
        let c = class(
            g,
            &ClassSpec {
                name: "Statement",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[
                    ("all", 0, all),
                    ("get", 0, first),
                    ("run", 0, run),
                    ("values", 0, values),
                    ("iterate", 0, iterate),
                    ("as", 1, as_class),
                    ("safeIntegers", 0, safe),
                    ("toString", 0, expanded),
                    ("finalize", 0, finalize),
                ],
                getters: &[
                    ("columnNames", names),
                    ("declaredTypes", declared),
                    ("columnTypes", types),
                    ("paramsCount", params),
                    ("readonly", readonly),
                    ("isFinalized", finalized),
                ],
                accessors: &[],
            },
        );
        symbol_method(g, c.proto, "dispose", "dispose", finalize);
        define(g, module, "Statement", c.ctor, 0);
        let cursor = class(
            g,
            &ClassSpec {
                name: "SQLiteIterator",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[("next", 0, next), ("return", 0, end)],
                getters: &[],
                accessors: &[],
            },
        );
        symbol_method(g, cursor.proto, "iterator", "iterator", identity);
        slot_set(g, c.proto, "iteratorProto", cursor.proto);
    }
}
#[derive(PartialEq, Clone, Copy)]
enum Read {
    All,
    Get,
    Run,
    Values,
    Iterate,
}
struct Reset(Rc<sql::Statement>);
impl Drop for Reset {
    fn drop(&mut self) {
        self.0.reset()
    }
}
fn execute(g: G, args: &HostArgs, mode: Read) -> Js<u64> {
    let obj = args.this().0;
    let st = state(g, obj)?;
    // SAFETY: the native method's receiver holds the database and row slots throughout the call.
    unsafe {
        let db_obj = slot_get(g, obj, "database");
        let _busy = st.db.enter(g, db_obj)?;
        let _timer = TimedCall(g, &st, Instant::now());
        let raw = st.raw(g)?;
        st.generation.set(st.generation.get() + 1);
        bind::apply(g, &raw, args, 0, st.db.strict)?;
        if mode == Read::Iterate {
            let cursor = make_cursor(
                g,
                Rc::new(Cursor {
                    st: st.clone(),
                    generation: st.generation.get(),
                    done: Cell::new(false),
                }),
            );
            slot_set(g, cursor, "statement", obj);
            return Ok(cursor);
        }
        let _reset = Reset(raw.clone());
        let result = if mode == Read::Run {
            UNDEF
        } else {
            new_array(g)
        };
        let mut i = 0;
        while st.step(g, db_obj, &raw)? {
            if mode == Read::Run {
                continue;
            }
            let row = rows::row(g, obj, &st, &raw, mode == Read::Values)?;
            if mode == Read::Get {
                return Ok(row);
            }
            glue::rjs_define_index(g, result, i, row);
            i += 1;
        }
        match mode {
            Read::Get => Ok(NULL),
            Read::Run => bind::changes(g, &*st.db.conn(g)?, st.safe.get()),
            _ => Ok(result),
        }
    }
}
std_fn!(fn all(g, args) {
    execute(g, &args, Read::All)
});
std_fn!(fn first(g, args) {
    execute(g, &args, Read::Get)
});
std_fn!(fn values(g, args) {
    execute(g, &args, Read::Values)
});
std_fn!(fn run(g, args) {
    execute(g, &args, Read::Run)
});
std_fn!(fn iterate(g, args) {
    execute(g, &args, Read::Iterate)
});

struct Cursor {
    st: Rc<StmtState>,
    generation: u64,
    done: Cell<bool>,
}
impl Cursor {
    fn end(&self) {
        if !self.done.replace(true) {
            self.st.reset_cursor(self.generation)
        }
    }
}
impl Drop for Cursor {
    fn drop(&mut self) {
        if self.done.get() {
            return;
        }
        if self.st.db.busy.get() {
            self.st
                .db
                .abandoned
                .borrow_mut()
                .push((Rc::downgrade(&self.st), self.generation));
        } else {
            guard::quiet(|| self.end())
        }
    }
}
host_state!(cursor, make_cursor, Rc<Cursor>, CURSOR, "SQLiteIterator");
std_fn!(fn identity(_g, args) {
    Ok(args.this().0)
});
fn advance(g: G, this: u64, stop: bool) -> Js<u64> {
    // SAFETY: the iterator keeps the statement and its database on the JS heap during iteration.
    unsafe {
        let cursor = cursor(g, this)?.clone();
        let st = &cursor.st;
        let obj = slot_get(g, this, "statement");
        let db_obj = slot_get(g, obj, "database");
        let _busy = st.db.enter(g, db_obj)?;
        let result = new_object(g, UNDEF);
        if !stop && !cursor.done.get() {
            if cursor.generation != st.generation.get() {
                return type_error(g, "This SQLite iterator was invalidated by a new execution");
            }
            let _timer = TimedCall(g, st, Instant::now());
            let raw = st.raw(g)?;
            let row = st.step(g, db_obj, &raw).and_then(|has| {
                if has {
                    rows::row(g, obj, st, &raw, false).map(Some)
                } else {
                    Ok(None)
                }
            });
            match row {
                Ok(Some(row)) => {
                    define(g, result, "value", row, 0);
                    define(g, result, "done", FALSE, 0);
                    return Ok(result);
                }
                Err(e) => {
                    cursor.end();
                    return Err(e);
                }
                Ok(None) => {}
            }
        }
        cursor.end();
        define(g, result, "done", TRUE, 0);
        define(g, result, "value", UNDEF, 0);
        Ok(result)
    }
}
std_fn!(fn next(g, args) {
    advance(g, args.this().0, false)
});
std_fn!(fn end(g, args) {
    advance(g, args.this().0, true)
});

macro_rules! method{
    ($name:ident,$g:ident,$args:ident,$st:ident,$body:block)=>{
        std_fn!(fn $name($g, $args) {
            let $st = state($g, $args.this().0)?;
            let _guard = $st.db.enter(
                $g,
                slot_get($g, $args.this().0, "database"),
            )?;
            $body
        });
    };
}
method!(expanded, g, args, st, {
    Ok(js_string(
        g,
        &st.raw
            .borrow()
            .as_ref()
            .map(|s| s.expanded_sql())
            .unwrap_or_default(),
    ))
});
method!(finalize, g, args, st, {
    st.finalize();
    Ok(UNDEF)
});
method!(finalized, g, args, st, { Ok(enc_bool(st.finalized())) });
method!(readonly, g, args, st, {
    Ok(enc_bool(st.raw(g)?.readonly()))
});
method!(params, g, args, st, {
    Ok(enc_i32(st.raw(g)?.params_count()))
});
method!(safe, g, args, st, {
    st.raw(g)?;
    if args.argc() == 0 {
        return Ok(enc_bool(st.safe.get()));
    }
    st.safe.set(to_bool(g, args.arg(0).0));
    Ok(args.this().0)
});
method!(as_class, g, args, st, {
    st.raw(g)?;
    let proto = try_option(g, args.arg(0).0, "prototype")?;
    if kind(g, proto) < KIND_OBJECT {
        return type_error(g, "Pass a class with a prototype to as()");
    }
    slot_set(g, args.this().0, "rowProto", proto);
    st.shape.borrow_mut().reset();
    Ok(args.this().0)
});
fn columns(g: G, st: &StmtState, mode: u8) -> Js<u64> {
    let raw = st.raw(g)?;
    if mode == 2 && st.types.borrow().is_none() {
        return Ok(NULL);
    }
    // SAFETY: every value goes directly onto the rooted array.
    unsafe {
        let result = new_array(g);
        for i in 0..raw.column_count() {
            let name = match mode {
                0 => Some(raw.column_name(i)),
                1 => raw.declared_type(i),
                _ => st
                    .types
                    .borrow()
                    .as_ref()
                    .and_then(|t| t.get(i as usize))
                    .map(|n| {
                        match n {
                            1 => "INTEGER",
                            2 => "REAL",
                            3 => "TEXT",
                            4 => "BLOB",
                            _ => "NULL",
                        }
                        .into()
                    }),
            };
            glue::rjs_define_index(g, result, i as u32, name.map_or(NULL, |s| js_string(g, &s)));
        }
        Ok(result)
    }
}
method!(names, g, args, st, { columns(g, &st, 0) });
method!(declared, g, args, st, { columns(g, &st, 1) });
method!(types, g, args, st, { columns(g, &st, 2) });
