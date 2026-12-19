use super::*;
use database::db;

const MODES: [&str; 3] = ["deferred", "immediate", "exclusive"];
struct Frame {
    db: Rc<DbState>,
    id: u64,
    outer: bool,
}
host_state!(frame, make, Rc<Frame>, SCOPE, "TransactionScope");

pub(super) unsafe fn install(g: G) {
    // SAFETY: root the unpublished prototype through Database.
    unsafe {
        let c = class(
            g,
            &ClassSpec {
                name: "TransactionScope",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[("commit", 0, commit), ("rollback", 0, rollback)],
                getters: &[("active", active)],
                accessors: &[],
            },
        );
        symbol_method(g, c.proto, "dispose", "dispose", dispose);
        slot_set(g, prototype(g, "Database"), "scopeProto", c.proto);
    }
}
impl Frame {
    fn start(g: G, obj: u64, mode: usize) -> Js<Self> {
        let db = db(g, obj)?;
        let _busy = db.enter(g, obj)?;
        let conn = db.conn(g)?;
        let id = db.next.get() + 1;
        db.next.set(id);
        let outer = !conn.in_transaction();
        let sql = if outer {
            format!("BEGIN {}", MODES[mode])
        } else {
            format!("SAVEPOINT sk_{id}")
        };
        error::result(g, conn.exec(&sql))?;
        db.frames.borrow_mut().push(id);
        Ok(Self {
            db: db.clone(),
            id,
            outer,
        })
    }
    fn unwind(&self, g: G, obj: u64) {
        // A callback that threw can leave nested scopes open. Rolling back its
        // savepoint invalidates every nested scope as well.
        let mut frames = self.db.frames.borrow_mut();
        if let Some(i) = frames.iter().position(|&id| id == self.id) {
            frames.truncate(i + 1);
        }
        drop(frames);
        let _ = self.finish(g, obj, false);
    }
    fn finish(&self, g: G, obj: u64, commit: bool) -> Js<()> {
        let _busy = self.db.enter(g, obj)?;
        let id = self.id;
        let last = self.db.frames.borrow().last().copied();
        if last != Some(id) {
            if !self.db.frames.borrow().contains(&id) {
                return Ok(());
            }
            // SAFETY: the scope is being ended by the current JS call.
            return unsafe { type_error(g, "End the inner SQLite transaction scope first") };
        }
        let sql = match (self.outer, commit) {
            (true, true) => "COMMIT".into(),
            (true, false) => "ROLLBACK".into(),
            (false, true) => format!("RELEASE sk_{id}"),
            (false, false) => format!("ROLLBACK TO sk_{id}; RELEASE sk_{id}"),
        };
        let conn = self.db.conn(g)?;
        if conn.in_transaction() {
            error::result(g, conn.exec(&sql))?
        }
        self.db.frames.borrow_mut().pop();
        Ok(())
    }
}
std_fn!(pub(super) fn begin(g, args) {
    let obj = args.this().0;
    let mode = choice(g, args.arg(0).0, &MODES, 0, "transaction mode")?;
    let scope = make(g, Rc::new(Frame::start(g, obj, mode)?));
    slot_set(g, scope, "database", obj);
    Ok(scope)
});
std_fn!(fn active(g, args) {
    let f = frame(g, args.this().0)?.clone();
    let _busy = f.db.enter(g, slot_get(g, args.this().0, "database"))?;
    Ok(enc_bool(f.db.frames.borrow().contains(&f.id)))
});
fn end(g: G, this: u64, commit: bool) -> Js<u64> {
    // SAFETY: the scope owns a private reference to its database.
    unsafe {
        let f = frame(g, this)?.clone();
        f.finish(g, slot_get(g, this, "database"), commit)?
    }
    Ok(UNDEF)
}
std_fn!(fn commit(g, args) {
    end(g, args.this().0, true)
});
std_fn!(fn rollback(g, args) {
    end(g, args.this().0, false)
});
std_fn!(fn dispose(g, args) {
    end(g, args.this().0, false)
});

std_fn!(pub(super) fn transaction(g, args) {
    let obj = args.this().0;
    let db = db(g, obj)?;
    let _busy = db.enter(g, obj)?;
    db.conn(g)?;
    let f = args.arg(0).0;
    if kind(g, f) != KIND_FUNCTION {
        return type_error(g, "Pass a function to transaction()");
    }
    let variant = |mode: usize| {
        let v = make_fn(g, MODES[mode], 0, invoke);
        slot_set(g, v, "database", obj);
        slot_set(g, v, "callback", f);
        slot_set(g, v, "mode", enc_i32(mode as i32));
        v
    };
    let default = variant(0);
    for (i, name) in MODES.iter().enumerate() {
        define(g, default, name, variant(i), 0)
    }
    Ok(default)
});
std_fn!(fn invoke(g, args) {
    let f = args.callee().0;
    let obj = slot_get(g, f, "database");
    let mode = dec_f64(slot_get(g, f, "mode")).unwrap_or_default() as usize;
    let tx = Frame::start(g, obj, mode)?;
    let argv: Vec<_> = (0..args.argc()).map(|i| args.arg(i).0).collect();
    let result = call(g, slot_get(g, f, "callback"), args.this().0, &argv).and_then(|v| {
        if kind(g, v) >= KIND_OBJECT {
            let then = try_option(g, v, "then").map_err(|_| tasks::pending_exception(g))?;
            if kind(g, then) == KIND_FUNCTION {
                return Err(error_value(
                    g,
                    1,
                    "A SQLite transaction must finish synchronously. Return a plain value instead of a promise",
                ));
            }
        }
        Ok(v)
    });
    match result {
        Ok(v) => {
            if tx.finish(g, obj, true).is_err() {
                let e = tasks::pending_exception(g);
                tx.unwind(g, obj);
                return Err(error::throw(g, e));
            }
            Ok(v)
        }
        Err(e) => {
            tx.unwind(g, obj);
            Err(error::throw(g, e))
        }
    }
});
