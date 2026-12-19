use super::*;
use std::collections::HashMap;
use std::sync::atomic::Ordering;

type Limits = (Option<u64>, Option<Duration>);
thread_local! {
    static LIMITS:RefCell<HashMap<usize,Limits>>=RefCell::new(HashMap::new());
    static ACTIVE:Cell<Option<(G,u64,usize,Instant)>>=const{Cell::new(None)};
    static DROPPING:Cell<u32>=const{Cell::new(0)};
}
pub(crate) fn limits(g: G, memory: Option<u64>, task: Option<Duration>) {
    LIMITS.with_borrow_mut(|m| m.insert(g as usize, (memory, task)));
}
pub(super) fn forget(g: G) {
    LIMITS.with_borrow_mut(|m| m.remove(&(g as usize)));
}
/// The isolate memory limit of this context, if any.
pub(super) fn memory(g: G) -> Option<u64> {
    LIMITS.with_borrow(|m| m.get(&(g as usize)).and_then(|l| l.0))
}
/// Runs `f`, in which SQLite callbacks fail without reaching JS: finalizers and teardown may run
/// inside a GC or another database's statement.
pub(super) fn quiet<R>(f: impl FnOnce() -> R) -> R {
    struct Exit;
    impl Drop for Exit {
        fn drop(&mut self) {
            DROPPING.set(DROPPING.get() - 1)
        }
    }
    DROPPING.set(DROPPING.get() + 1);
    let _exit = Exit;
    f()
}
pub(super) fn dropping() -> bool {
    DROPPING.get() != 0
}
/// True once the context's worker is terminating or its isolate has ended.
pub(super) fn ended(owner: ContextId) -> impl Fn() -> bool + Send + Sync + Clone + 'static {
    let worker = redjs::webapi::worker::terminating(owner);
    let isolate = crate::permissions::of(owner);
    move || {
        worker.as_ref().is_some_and(|w| w.load(Ordering::Acquire))
            || isolate.as_ref().is_some_and(|s| !s.alive())
    }
}
pub(super) fn task_time(g: G) -> Option<Duration> {
    LIMITS.with_borrow(|m| m.get(&(g as usize)).and_then(|l| l.1))
}
pub(super) fn configure(g: G, conn: &mut Connection, memory: bool) -> Result<(), sql::Error> {
    let ended = ended(tasks::owner(g));
    let (bytes, time) = LIMITS.with_borrow(|m| m.get(&(g as usize)).copied().unwrap_or_default());
    let budget = match bytes {
        Some(bytes) => Some(bound(conn, bytes, memory)?),
        None => None,
    };
    conn.progress_handler(budget, move || {
        ended()
            || time.is_some_and(|t| {
                ACTIVE
                    .get()
                    .is_some_and(|(_, _, _, start)| start.elapsed() >= t)
            })
    });
    Ok(())
}
/// Applies an isolate's memory limit and returns the budget for page caches, schemas and
/// statements, which the progress handler enforces.
pub(super) fn bound(conn: &mut Connection, bytes: u64, memory: bool) -> Result<u64, sql::Error> {
    conn.limit_length((bytes / 4).min(1 << 30) as i32);
    conn.exec(&format!(
        "PRAGMA cache_size=-{}",
        (bytes / 8192).clamp(1, 2048)
    ))?;
    if memory {
        conn.as_image()?;
        conn.size_limit((bytes / 2).min(i64::MAX as u64) as i64)?;
    }
    conn.lock_limits();
    Ok(bytes / 2)
}
pub(super) struct Busy<'a> {
    db: &'a DbState,
    previous: Option<(G, u64, usize, Instant)>,
    object: u64,
}
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        quiet(|| {
            for (weak, generation) in self.db.abandoned.take() {
                if let Some(st) = weak.upgrade() {
                    st.reset_cursor(generation)
                }
            }
            drop(self.db.parked.take());
        });
        ACTIVE.set(self.previous);
        self.db.busy.set(false);
        std::hint::black_box(self.object);
    }
}
pub(super) fn current(id: usize) -> Option<(G, u64)> {
    if dropping() {
        return None;
    }
    ACTIVE
        .get()
        .filter(|(_, _, key, _)| *key == id)
        .map(|(g, v, _, _)| (g, v))
}
impl DbState {
    pub(super) fn enter(&self, g: G, object: u64) -> Js<Busy<'_>> {
        if self.busy.replace(true) {
            // SAFETY: an entry point on the owning JS thread.
            return unsafe { type_error(g, "This database connection is busy executing a query") };
        }
        let previous = ACTIVE.replace(Some((g, object, self.id, Instant::now())));
        let busy = Busy {
            db: self,
            previous,
            object,
        };
        // SAFETY: the receiver roots the database object during this entry point.
        unsafe {
            if slot_get(g, object, "sqlFailed") == TRUE {
                slot_set(g, object, "sqlFailed", FALSE);
                slot_set(g, object, "sqlError", UNDEF);
            }
        }
        Ok(busy)
    }
    pub(super) fn advise(&self, g: G, sql: &str, start: Instant) {
        if cfg!(feature = "prod") || !self.window || start.elapsed() <= Duration::from_millis(8) {
            return;
        }
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        sql.hash(&mut hash);
        // SAFETY: only called on the window thread while handling a native method.
        unsafe {
            host::perf_advise(
                g,
                "slow-query",
                &hash.finish().to_string(),
                "slow-query: A SQLite query blocked the window for over 8 ms. Run long queries with SQL or in a worker.",
            );
        }
    }
}
