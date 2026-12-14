//! Shared slot pools: the app's `SharedPool`, an isolate's `shared:<name>` module and the `Slot`
//! leases both sides hold. The app's slot table decides who holds what; a lease is an ArrayBuffer
//! over the slot that its side alone can reach, revoked before the slot changes hands.

use super::*;
use redjs::capi;
use redjs::glue;
use redjs::webapi::abort;
use sk_isolate::pool::{self, Grant, Refusal, Sent, Side, Table};
use sk_isolate::region::Region;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// `limits.shared` when an isolate is granted pools without one.
pub(super) const SHARED_DEFAULT: u64 = 128 << 20;
/// The most `limits.shared` and one pool can be.
pub(super) const SHARED_MAX: u64 = 1 << 30;

/// A pool as the isolate is granted it.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct SharedGrant {
    pub name: String,
    pub slots: u32,
    pub slot_size: u64,
    #[serde(skip)]
    pub region: Option<Arc<Region>>,
}

/// A promise and what settles it, protected until it settles; dropped unsettled, it is let go on
/// a later turn of its context, outside any collection.
struct Pending {
    owner: ContextId,
    resolve: u64,
    reject: u64,
    receive: bool,
    next: bool,
    signal: Option<(u64, u64)>,
}

impl Pending {
    unsafe fn new(g: G, receive: bool, next: bool) -> (u64, Self) {
        unsafe {
            let (mut resolve, mut reject, mut promise) = (UNDEF, UNDEF, UNDEF);
            redjs::ffi::redjs_promise_create(g, &mut resolve, &mut reject, &mut promise);
            redjs::ffi::redjs_protect(g, resolve);
            redjs::ffi::redjs_protect(g, reject);
            (
                promise,
                Self {
                    owner: Context::from_raw(g).id(),
                    resolve,
                    reject,
                    receive,
                    next,
                    signal: None,
                },
            )
        }
    }

    unsafe fn unwatch(&mut self, g: G) {
        unsafe {
            if let Some((signal, listener)) = self.signal.take() {
                let _ = call(
                    g,
                    get(g, signal, "removeEventListener"),
                    signal,
                    &[js_string(g, "abort"), listener],
                );
                redjs::ffi::redjs_unprotect(g, listener);
                redjs::ffi::redjs_unprotect(g, signal);
            }
        }
    }

    unsafe fn finish(mut self, g: G, outcome: Result<u64, u64>) {
        unsafe {
            self.unwatch(g);
            let (f, v) = match outcome {
                Ok(v) => (self.resolve, v),
                Err(e) => (self.reject, e),
            };
            let _ = call(g, f, UNDEF, &[v]);
            redjs::ffi::redjs_unprotect(g, self.resolve);
            redjs::ffi::redjs_unprotect(g, self.reject);
            self.resolve = UNDEF;
        }
    }

    unsafe fn grant(self, g: G, slot: u64) {
        unsafe {
            let v = if self.next {
                step(g, slot, false)
            } else {
                slot
            };
            self.finish(g, Ok(v));
        }
    }

    /// The pool closed: a waiting `next()` ends the loop, the rest reject.
    unsafe fn closed(self, g: G) {
        unsafe {
            if self.next {
                let done = step(g, UNDEF, true);
                self.finish(g, Ok(done));
            } else {
                let e = host::error(g, "InvalidStateError", "The pool is closed");
                self.finish(g, Err(e));
            }
        }
    }

    unsafe fn abandon(mut self, g: G) {
        unsafe {
            self.unwatch(g);
            redjs::ffi::redjs_unprotect(g, self.resolve);
            redjs::ffi::redjs_unprotect(g, self.reject);
            self.resolve = UNDEF;
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.resolve == UNDEF {
            return;
        }
        let values = [Some(self.resolve), Some(self.reject)]
            .into_iter()
            .chain(self.signal.iter().flat_map(|(s, l)| [Some(*s), Some(*l)]))
            .flatten()
            .collect::<Vec<_>>();
        redjs::webapi::messaging::run_on(self.owner, move |g| {
            for v in values {
                unsafe { redjs::ffi::redjs_unprotect(g, v) }
            }
        });
    }
}

unsafe fn step(g: G, value: u64, done: bool) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "value", value, 0);
        define(g, o, "done", enc_bool(done), 0);
        o
    }
}

struct Weak {
    group: G,
    weak: G,
}

impl Weak {
    unsafe fn new(g: G, v: u64) -> Self {
        unsafe {
            let group = capi::JSContextGetGroup(g);
            Self {
                group,
                weak: capi::JSWeakCreate(group, v as _),
            }
        }
    }

    unsafe fn get(&self) -> Option<u64> {
        let object = unsafe { capi::JSWeakGetObject(self.weak) };
        (!object.is_null()).then_some(object as u64)
    }
}

impl Drop for Weak {
    fn drop(&mut self) {
        unsafe { capi::JSWeakRelease(self.group, self.weak) }
    }
}

/// A lease's own view of whether it was given up, shared with its buffer's release.
struct Live {
    settled: Arc<AtomicBool>,
    buffer: Weak,
}

/// What a lease's buffer keeps until its release runs.
struct Release {
    _region: Arc<Region>,
    settled: Arc<AtomicBool>,
    orphan: Option<Box<dyn FnOnce() + Send>>,
}

unsafe extern "C" fn release(_: *mut c_void, ctx: *mut c_void) {
    // SAFETY: `ctx` is the box `lease` made for this buffer, which the engine releases once.
    let release = unsafe { Box::from_raw(ctx as *mut Release) };
    // A collected lease nobody gave up: its slot is free again. This runs inside a collection, so
    // the slot goes back on a later turn.
    if !release.settled.swap(true, Ordering::AcqRel)
        && let Some(orphan) = release.orphan
    {
        orphan();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ending {
    Open,
    Closed,
    Ended(Exit),
}

pub(super) struct Pool {
    side: Side,
    /// The app's pool id, or the isolate's index of the grant.
    key: u64,
    slots: u32,
    slot_size: u64,
    context: usize,
    owner: ContextId,
    region: RefCell<Option<Arc<Region>>>,
    /// The app's alone.
    table: RefCell<Option<Table>>,
    /// The app's: the isolate and its index of this pool, once granted.
    granted: Cell<Option<(u64, u32)>>,
    /// Its name in `shared:`; the isolate's, and the app's once granted.
    name: RefCell<String>,
    /// The isolate's: the endpoint that sends its frames.
    isolate: Cell<u64>,
    /// The app's: the name of the isolate it is granted to.
    isolate_name: RefCell<String>,
    waiters: RefCell<HashMap<u64, Pending>>,
    leases: RefCell<HashMap<u32, Live>>,
    ready: RefCell<VecDeque<Grant>>,
    scheduled: Cell<bool>,
    next: Cell<u64>,
    ending: Cell<Ending>,
    /// The isolate's script can no longer reach the pool's memory.
    stopped: Arc<AtomicBool>,
    object: Cell<Option<u64>>,
}

impl Pool {
    fn new(side: Side, key: u64, slots: u32, slot_size: u64, g: G, region: Arc<Region>) -> Self {
        Self {
            side,
            key,
            slots,
            slot_size,
            context: g as usize,
            owner: unsafe { Context::from_raw(g) }.id(),
            region: RefCell::new(Some(region)),
            table: RefCell::new((side == Side::App).then(|| Table::new(slots, slot_size))),
            granted: Cell::new(None),
            name: RefCell::default(),
            isolate: Cell::new(0),
            isolate_name: RefCell::default(),
            waiters: RefCell::default(),
            leases: RefCell::default(),
            ready: RefCell::default(),
            scheduled: Cell::new(false),
            next: Cell::new(1),
            ending: Cell::new(Ending::Open),
            stopped: Arc::new(AtomicBool::new(false)),
            object: Cell::new(None),
        }
    }

    fn token(&self) -> u64 {
        let id = self.next.get();
        self.next.set(id + 1);
        id
    }

    pub(super) fn waiting(&self) -> usize {
        self.waiters.borrow().len()
    }

    /// Bytes mapped for the pool now.
    pub(super) fn mapped(&self) -> u64 {
        self.region.borrow().as_ref().map_or(0, |r| r.len() as u64)
    }

    fn table<T>(&self, f: impl FnOnce(&mut Table) -> T) -> T {
        f(self.table.borrow_mut().as_mut().expect("the app's pool"))
    }

    /// The isolate's endpoint for this pool, on this side's thread.
    fn endpoint(&self) -> Option<Rc<Endpoint>> {
        match self.side {
            Side::App => self.granted.get().and_then(|(id, _)| endpoint(id)),
            Side::Isolate => plugin(self.isolate.get()),
        }
    }

    fn index(&self) -> u32 {
        match self.side {
            Side::App => self.granted.get().map_or(0, |(_, i)| i),
            Side::Isolate => self.key as u32,
        }
    }

    /// Sends a control frame to the other side.
    fn tell(&self, frame: Frame) -> bool {
        self.endpoint()
            .is_some_and(|e| e.send(frame, Charge::new(&e.budget)))
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        for (_, live) in self.leases.get_mut().drain() {
            live.settled.store(true, Ordering::Release);
        }
    }
}

thread_local! {
    /// The app's pools on this thread, by id.
    static POOLS: RefCell<HashMap<u64, std::rc::Weak<Pool>>> = RefCell::new(HashMap::new());
}

fn app_pool(id: u64) -> Option<Rc<Pool>> {
    POOLS.with(|p| p.borrow().get(&id).and_then(std::rc::Weak::upgrade))
}

struct PoolRef(Rc<Pool>);
struct Lease {
    pool: Rc<Pool>,
    index: u32,
    byte_length: u64,
    tag: u32,
    settled: Arc<AtomicBool>,
}

fn pool_class() -> capi::JSClassRef {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS.get_or_init(|| unsafe { make_host_class::<PoolRef>("SharedPool") as usize }) as _
}

fn slot_class() -> capi::JSClassRef {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS.get_or_init(|| unsafe { make_host_class::<Lease>("Slot") as usize }) as _
}

unsafe fn this_pool(g: G, this: u64) -> Js<Rc<Pool>> {
    unsafe {
        match host_data::<PoolRef>(g, pool_class(), this) {
            Some(p) => Ok(p.0.clone()),
            None => type_error(g, "this is not a SharedPool"),
        }
    }
}

unsafe fn this_lease<'a>(g: G, this: u64) -> Js<&'a mut Lease> {
    unsafe {
        match host_data::<Lease>(g, slot_class(), this) {
            Some(l) => Ok(l),
            None => type_error(g, "this is not a Slot"),
        }
    }
}

unsafe fn invalid_state<T>(g: G, message: &str) -> Js<T> {
    unsafe {
        glue::rjs_throw(g, host::error(g, "InvalidStateError", message));
        Err(Thrown)
    }
}

/// The error an operation on a pool whose isolate ended rejects with.
unsafe fn ended_error(g: G, pool: &Pool, why: Exit) -> u64 {
    unsafe {
        let (id, name) = match pool.granted.get() {
            Some((id, _)) => (id, pool.isolate_name.borrow().clone()),
            None => (0, String::new()),
        };
        let code = why.code();
        binding::error(
            g,
            id,
            &name,
            code,
            &format!("The isolate ended with reason {code}"),
        )
    }
}

unsafe fn whole(g: G, v: u64, max: u64, what: &str) -> Js<u64> {
    unsafe {
        let n = number(g, v)?;
        if n.fract() != 0.0 || !(0.0..=max as f64).contains(&n) {
            return range_error(g, &format!("{what} must be an integer from 0 to {max}"));
        }
        Ok(n as u64)
    }
}

std_fn!(fn pool_construct(g, args) {
    let bag = args.arg(0).0;
    if kind(g, bag) != KIND_OBJECT {
        return type_error(g, "SharedPool: pass { slots, slotSize }");
    }
    let slots = whole(g, try_option(g, bag, "slots")?, u64::from(pool::MAX_SLOTS), "SharedPool: slots")?;
    let size = whole(g, try_option(g, bag, "slotSize")?, SHARED_MAX, "SharedPool: slotSize")?;
    if slots == 0 || size == 0 {
        return range_error(g, "SharedPool: slots and slotSize must be at least 1");
    }
    let Some((slot_size, bytes)) = pool::layout(slots as u32, size).filter(|(_, n)| *n <= SHARED_MAX) else {
        return range_error(g, &format!("SharedPool: {slots} slots of {size} bytes are more than the {SHARED_MAX} bytes a pool can map"));
    };
    let region = match Region::new(bytes as usize) {
        Ok(r) => Arc::new(r),
        Err(e) => return range_error(g, &format!("SharedPool: {bytes} bytes could not be mapped: {e}")),
    };
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let pool = Rc::new(Pool::new(Side::App, id, slots as u32, slot_size, g, region));
    POOLS.with(|p| {
        let mut p = p.borrow_mut();
        p.retain(|_, w| w.strong_count() > 0);
        p.insert(id, Rc::downgrade(&pool));
    });
    Ok(new_pool_object(g, pool))
});

unsafe fn new_pool_object(g: G, pool: Rc<Pool>) -> u64 {
    unsafe {
        let o = host_create(
            g,
            pool_class(),
            prototype(g, "SharedPool"),
            PoolRef(pool.clone()),
        );
        define(g, o, "slots", enc_f64(f64::from(pool.slots)), 1 | 4);
        define(g, o, "slotSize", enc_f64(pool.slot_size as f64), 1 | 4);
        o
    }
}

unsafe fn signal_of(g: G, options: u64) -> Js<Option<u64>> {
    unsafe {
        if options == UNDEF {
            return Ok(None);
        }
        if kind(g, options) != KIND_OBJECT {
            return type_error(g, "Pass an options object");
        }
        match try_option(g, options, "signal")? {
            UNDEF => Ok(None),
            s if abort::is_signal(g, s) => Ok(Some(s)),
            _ => type_error(g, "signal must be an AbortSignal"),
        }
    }
}

std_fn!(fn on_abort(g, args) {
    let key = args.arg(1).as_number().unwrap_or(-1.0) as u64;
    let request = args.arg(2).as_number().unwrap_or(-1.0) as u64;
    let pool = if args.arg(0).as_number() == Some(0.0) {
        app_pool(key)
    } else {
        current(g).and_then(|e| e.pools.borrow().get(key as usize).cloned())
    };
    let Some(pool) = pool else { return Ok(UNDEF) };
    let Some(pending) = pool.waiters.borrow_mut().remove(&request) else { return Ok(UNDEF) };
    match pool.side {
        Side::App => {
            pool.table(|t| t.cancel(Side::App, request));
        }
        Side::Isolate => {
            pool.tell(Frame::SlotCancel(pool.index(), request));
        }
    }
    let signal = pending.signal.map_or(UNDEF, |(s, _)| s);
    let reason = get(g, signal, "reason");
    pending.finish(g, Err(reason));
    Ok(UNDEF)
});

/// Registers a waiter for `request`. False when `signal` aborted while its listener was added: the
/// promise is then rejected and nothing waits.
unsafe fn wait(
    g: G,
    pool: &Pool,
    request: u64,
    signal: Option<u64>,
    receive: bool,
    next: bool,
) -> Js<(u64, bool)> {
    unsafe {
        let (promise, mut pending) = Pending::new(g, receive, next);
        if let Some(s) = signal {
            let side = if pool.side == Side::App { 0.0 } else { 1.0 };
            let f = make_fn(g, "abort", 1, on_abort);
            let listener = call(
                g,
                get(g, f, "bind"),
                f,
                &[
                    UNDEF,
                    enc_f64(side),
                    enc_f64(pool.key as f64),
                    enc_f64(request as f64),
                ],
            )
            .map_err(|e| {
                glue::rjs_throw(g, e);
                Thrown
            })?;
            let once = new_object(g, UNDEF);
            define(g, once, "once", TRUE, 0);
            let added = call(
                g,
                get(g, s, "addEventListener"),
                s,
                &[js_string(g, "abort"), listener, once],
            );
            redjs::ffi::redjs_protect(g, s);
            redjs::ffi::redjs_protect(g, listener);
            pending.signal = Some((s, listener));
            if let Err(e) = added {
                pending.abandon(g);
                glue::rjs_throw(g, e);
                return Err(Thrown);
            }
            // Adding the listener ran script, which may have aborted before anything waited.
            if abort::is_aborted(g, s) {
                pending.finish(g, Err(get(g, s, "reason")));
                return Ok((promise, false));
            }
        }
        pool.waiters.borrow_mut().insert(request, pending);
        Ok((promise, true))
    }
}

unsafe fn refusal(g: G, pool: &Pool, why: Refusal) -> u64 {
    unsafe {
        match why {
            Refusal::Ended => ended_error(g, pool, pool_exit(pool)),
            Refusal::Closed => host::error(g, "InvalidStateError", "The pool is closed"),
            Refusal::Full | Refusal::Invalid => {
                error_value(g, 2, "The pool has 1024 pending calls on this side")
            }
        }
    }
}

unsafe fn refuse(g: G, pool: &Pool, why: Refusal) -> u64 {
    unsafe { host::rejected_with(g, refusal(g, pool, why)) }
}

fn pool_exit(pool: &Pool) -> Exit {
    match pool.ending.get() {
        Ending::Ended(why) => why,
        _ => Exit::Terminated,
    }
}

/// `acquire`, `receive` and an iterator's `next` on either side.
unsafe fn request(g: G, pool: &Rc<Pool>, receive: bool, options: u64, next: bool) -> Js<u64> {
    unsafe {
        let signal = signal_of(g, options)?;
        if let Some(s) = signal
            && abort::is_aborted(g, s)
        {
            return Ok(host::rejected_with(g, get(g, s, "reason")));
        }
        // The app's close stays the answer after its isolate ends too.
        let closed = pool.ending.get() == Ending::Closed
            || (pool.side == Side::App && pool.table(|t| t.closed()));
        if closed && next {
            return Ok(host::resolved(g, step(g, UNDEF, true)));
        }
        if closed {
            return Ok(refuse(g, pool, Refusal::Closed));
        }
        if receive && matches!(pool.ending.get(), Ending::Ended(_)) {
            return Ok(refuse(g, pool, Refusal::Ended));
        }
        if pool
            .endpoint()
            .is_some_and(|e| e.pending_count() >= PENDING_LIMIT)
        {
            return Ok(refuse(g, pool, Refusal::Full));
        }
        let id = pool.token();
        // Waiting first: what fails there, or aborts, has taken nothing from the pool.
        let (promise, waiting) = wait(g, pool, id, signal, receive, next)?;
        if !waiting {
            return Ok(promise);
        }
        match pool.side {
            Side::App => {
                let decided = pool.table(|t| {
                    if receive {
                        t.receive(Side::App, id)
                    } else {
                        t.acquire(Side::App, id)
                    }
                });
                match decided {
                    Ok(Some(grant)) => dispatch(g, pool, grant),
                    Ok(None) => {}
                    Err(why) => {
                        let pending = pool.waiters.borrow_mut().remove(&id);
                        if let Some(p) = pending {
                            p.finish(g, Err(refusal(g, pool, why)));
                        }
                    }
                }
                Ok(promise)
            }
            Side::Isolate => {
                let index = pool.index();
                let frame = if receive {
                    Frame::SlotReceive(index, id)
                } else {
                    Frame::SlotAcquire(index, id)
                };
                if !pool.tell(frame) {
                    let pending = pool.waiters.borrow_mut().remove(&id);
                    if let Some(p) = pending {
                        p.finish(
                            g,
                            Err(host::error(g, "InvalidStateError", "The pool is closed")),
                        );
                    }
                }
                Ok(promise)
            }
        }
    }
}

std_fn!(fn pool_acquire(g, args) {
    let pool = this_pool(g, args.this().0)?;
    request(g, &pool, false, args.arg(0).0, false)
});

std_fn!(fn pool_receive(g, args) {
    let pool = this_pool(g, args.this().0)?;
    request(g, &pool, true, args.arg(0).0, false)
});

std_fn!(fn pool_iterator(g, args) {
    let this = args.this().0;
    this_pool(g, this)?;
    let it = new_object(g, glue::rjs_async_iterator_prototype(g));
    slot_set(g, it, "pool", this);
    static_fn(g, it, "next", 0, iterator_next);
    static_fn(g, it, "return", 0, iterator_return);
    Ok(it)
});

std_fn!(fn iterator_next(g, args) {
    let pool = this_pool(g, slot_get(g, args.this().0, "pool"))?;
    request(g, &pool, true, UNDEF, true)
});

std_fn!(fn iterator_return(g, args) {
    Ok(host::resolved(g, step(g, args.arg(0).0, true)))
});

std_fn!(fn pool_close(g, args) {
    let pool = this_pool(g, args.this().0)?;
    close(g, &pool);
    Ok(UNDEF)
});

/// The app closes its pool: no more handoffs, waiters reject, slots sent but not received are
/// freed, and the isolate gives back what it holds once its script can no longer reach it.
unsafe fn close(g: G, pool: &Rc<Pool>) {
    unsafe {
        if pool.table(|t| t.closed()) {
            return;
        }
        if pool.ending.get() == Ending::Open {
            pool.ending.set(Ending::Closed);
        }
        let waiting = pool.table(|t| t.close());
        for (side, request) in waiting {
            let pending = (side == Side::App)
                .then(|| pool.waiters.borrow_mut().remove(&request))
                .flatten();
            if let Some(p) = pending {
                p.closed(g);
            }
        }
        settle_ready(g, pool, None);
        let told = pool.granted.get().is_some()
            && pool.endpoint().is_some_and(|e| e.backend.exit().is_none())
            && pool.tell(Frame::PoolClose(pool.index()));
        if !told
            && pool
                .endpoint()
                .is_none_or(|e| e.backend.finished().is_some())
        {
            reclaim(g, pool);
        }
        settle_memory(pool);
    }
}

/// Frees what the isolate's side held, for the app's waiters first.
unsafe fn reclaim(g: G, pool: &Rc<Pool>) {
    unsafe {
        for grant in pool.table(|t| t.reclaim()) {
            dispatch(g, pool, grant);
        }
    }
}

/// Grants not yet handed out when the pool closes or its isolate ends: their waiters settle as the
/// waiting ones do, and their slots go back.
unsafe fn settle_ready(g: G, pool: &Rc<Pool>, ended: Option<Exit>) {
    unsafe {
        let ready: Vec<Grant> = pool.ready.borrow_mut().drain(..).collect();
        for grant in ready {
            let pending = pool.waiters.borrow_mut().remove(&grant.request);
            decline(g, pool, grant.slot);
            if let Some(p) = pending {
                match ended {
                    Some(why) => p.finish(g, Err(ended_error(g, pool, why))),
                    None => p.closed(g),
                }
            }
        }
    }
}

/// Unmaps a pool the app closed once neither side can reach it; buffers still around keep it. An
/// ended isolate alone keeps it: the app may still acquire.
fn settle_memory(pool: &Pool) {
    let idle = pool.table(|t| t.idle());
    if idle && pool.table(|t| t.closed()) && pool.leases.borrow().is_empty() {
        pool.region.borrow_mut().take();
    }
}

std_fn!(fn slot_index(g, args) {
    Ok(enc_f64(f64::from(this_lease(g, args.this().0)?.index)))
});
std_fn!(fn slot_length(g, args) {
    Ok(enc_f64(this_lease(g, args.this().0)?.byte_length as f64))
});
std_fn!(fn slot_tag(g, args) {
    Ok(enc_f64(f64::from(this_lease(g, args.this().0)?.tag)))
});
std_fn!(fn slot_bytes(g, args) {
    let this = args.this().0;
    this_lease(g, this)?;
    Ok(slot_get(g, this, "bytes"))
});

/// Revokes a lease's buffer, and every view of it, before its slot changes hands.
unsafe fn give_up(g: G, this: u64, lease: &Lease) -> Js<()> {
    unsafe {
        if lease.settled.swap(true, Ordering::AcqRel) {
            return invalid_state(g, "The slot was already sent or released");
        }
        let buffer = slot_get(g, this, "bytes");
        if Context::from_raw(g)
            .arraybuffer_revoke(Value(buffer))
            .is_err()
        {
            lease.settled.store(false, Ordering::Release);
            return invalid_state(
                g,
                "The slot's bytes are in use by a native call; try again when it returns",
            );
        }
        lease.pool.leases.borrow_mut().remove(&lease.index);
        Ok(())
    }
}

std_fn!(fn slot_send(g, args) {
    let this = args.this().0;
    let pool = this_lease(g, this)?.pool.clone();
    // Converting runs script, which may use this slot: the lease is borrowed only after.
    let len = match args.arg(0).0 {
        UNDEF => pool.slot_size,
        v => whole(g, v, pool.slot_size, "Slot.send: byteLength")?,
    };
    let tag = match args.arg(1).0 {
        UNDEF => 0,
        v => whole(g, v, u64::from(u32::MAX), "Slot.send: tag")? as u32,
    };
    let lease = this_lease(g, this)?;
    if lease.settled.load(Ordering::Acquire) {
        return invalid_state(g, "The slot was already sent or released");
    }
    let sent = Sent { len, tag };
    match pool.side {
        Side::App => {
            match pool.table(|t| t.check_send(Side::App, lease.index, len)) {
                Ok(()) => {}
                Err(Refusal::Ended) => {
                    glue::rjs_throw(g, ended_error(g, &pool, pool_exit(&pool)));
                    return Err(Thrown);
                }
                Err(Refusal::Closed) => return invalid_state(g, "The pool is closed"),
                Err(_) => return invalid_state(g, "The app does not hold this slot"),
            }
            give_up(g, this, lease)?;
            if let Ok(Some(grant)) = pool.table(|t| t.send(Side::App, lease.index, sent)) {
                dispatch(g, &pool, grant);
            }
        }
        Side::Isolate => {
            if pool.ending.get() != Ending::Open {
                return invalid_state(g, "The pool is closed");
            }
            give_up(g, this, lease)?;
            pool.tell(Frame::SlotSend(pool.index(), lease.index, len, tag));
        }
    }
    Ok(UNDEF)
});

std_fn!(fn slot_release(g, args) {
    let this = args.this().0;
    let lease = this_lease(g, this)?;
    let pool = lease.pool.clone();
    give_up(g, this, lease)?;
    match pool.side {
        Side::App => {
            if let Ok(Some(grant)) = pool.table(|t| t.release(Side::App, lease.index)) {
                dispatch(g, &pool, grant);
            }
            settle_memory(&pool);
        }
        Side::Isolate => {
            if !pool.stopped.load(Ordering::Acquire) {
                pool.tell(Frame::SlotRelease(pool.index(), lease.index));
            }
        }
    }
    Ok(UNDEF)
});

/// A `Slot` over `slot` for this side, its buffer the only way to its bytes.
unsafe fn lease(g: G, pool: &Rc<Pool>, slot: u32, sent: Option<Sent>) -> Result<u64, u64> {
    unsafe {
        let Some(region) = pool.region.borrow().clone() else {
            return Err(host::error(g, "InvalidStateError", "The pool is closed"));
        };
        let settled = Arc::new(AtomicBool::new(false));
        let orphan = orphan(pool, slot);
        let ctx = Box::into_raw(Box::new(Release {
            _region: region.clone(),
            settled: settled.clone(),
            orphan: Some(orphan),
        }));
        let at = region.as_ptr().add(slot as usize * pool.slot_size as usize);
        let c = Context::from_raw(g);
        let buffer =
            match c.arraybuffer_lease(at.cast(), pool.slot_size as usize, release, ctx.cast()) {
                Ok(b) => b.0,
                Err(_) => {
                    drop(Box::from_raw(ctx));
                    return Err(error_value(g, 2, "The slot's buffer could not be made"));
                }
            };
        let Sent { len, tag } = sent.unwrap_or(Sent {
            len: pool.slot_size,
            tag: 0,
        });
        let object = host_create(
            g,
            slot_class(),
            prototype(g, "Slot"),
            Lease {
                pool: pool.clone(),
                index: slot,
                byte_length: len,
                tag,
                settled: settled.clone(),
            },
        );
        slot_set(g, object, "bytes", buffer);
        pool.leases.borrow_mut().insert(
            slot,
            Live {
                settled,
                buffer: Weak::new(g, buffer),
            },
        );
        Ok(object)
    }
}

/// What a collected lease does: gives its slot back on a later turn.
fn orphan(pool: &Pool, slot: u32) -> Box<dyn FnOnce() + Send> {
    match pool.side {
        Side::App => {
            let queue = AppQueue::for_owner(pool.owner);
            let id = pool.key;
            Box::new(move || {
                queue.post(move |g| {
                    if let Some(pool) = app_pool(id) {
                        unsafe { orphaned(g, &pool, slot) }
                    }
                });
            })
        }
        Side::Isolate => {
            let Some(e) = pool.endpoint() else {
                return Box::new(|| {});
            };
            let (backend, budget, stopped, index, owner) = (
                e.backend.clone(),
                e.budget.clone(),
                pool.stopped.clone(),
                pool.index(),
                pool.owner,
            );
            Box::new(move || {
                redjs::webapi::messaging::run_on(owner, move |_| {
                    if !stopped.load(Ordering::Acquire) {
                        backend.send(
                            true,
                            Envelope {
                                frame: Frame::SlotRelease(index, slot),
                                charge: Charge::new(&budget),
                            },
                        );
                    }
                });
            })
        }
    }
}

unsafe fn orphaned(g: G, pool: &Rc<Pool>, slot: u32) {
    unsafe {
        if pool
            .leases
            .borrow()
            .get(&slot)
            .is_some_and(|l| l.settled.load(Ordering::Acquire))
        {
            pool.leases.borrow_mut().remove(&slot);
        }
        if let Ok(Some(grant)) = pool.table(|t| t.release(Side::App, slot)) {
            dispatch(g, pool, grant);
        }
        settle_memory(pool);
    }
}

/// Hands a grant to its side: the app's waiters on a microtask, so an abort in the same turn
/// still gets its slot back; the isolate's by a frame.
unsafe fn dispatch(g: G, pool: &Rc<Pool>, grant: Grant) {
    unsafe {
        match grant.side {
            Side::App => {
                pool.ready.borrow_mut().push_back(grant);
                if !pool.scheduled.replace(true) {
                    let f = make_fn(g, "grant", 0, drain_ready);
                    let bound = call(g, get(g, f, "bind"), f, &[UNDEF, enc_f64(pool.key as f64)]);
                    match bound {
                        Ok(task) if glue::rjs_queue_microtask(g, task) == 0 => {}
                        _ => {
                            pool.scheduled.set(false);
                            hand_out(g, pool);
                        }
                    }
                }
            }
            Side::Isolate => {
                let sent = grant.sent.map(|s| (s.len, s.tag));
                pool.tell(Frame::SlotLease(
                    pool.index(),
                    grant.request,
                    grant.slot,
                    sent,
                ));
            }
        }
    }
}

std_fn!(fn drain_ready(g, args) {
    let id = args.arg(0).as_number().unwrap_or(-1.0) as u64;
    if let Some(pool) = app_pool(id) {
        pool.scheduled.set(false);
        hand_out(g, &pool);
    }
    Ok(UNDEF)
});

unsafe fn hand_out(g: G, pool: &Rc<Pool>) {
    unsafe {
        loop {
            let Some(grant) = pool.ready.borrow_mut().pop_front() else {
                break;
            };
            let pending = pool.waiters.borrow_mut().remove(&grant.request);
            match (pending, grant.sent) {
                (Some(p), sent) => match lease(g, pool, grant.slot, sent) {
                    Ok(slot) => p.grant(g, slot),
                    Err(e) => {
                        decline(g, pool, grant.slot);
                        p.finish(g, Err(e));
                    }
                },
                (None, Some(sent)) if hand_on(g, pool, grant.slot, sent) => {}
                (None, _) => decline(g, pool, grant.slot),
            }
        }
    }
}

/// A received slot whose receive went away goes to the earliest receive still waiting on this
/// side, so receives get slots in send order. False when none waits: the caller gives it back.
unsafe fn hand_on(g: G, pool: &Rc<Pool>, slot: u32, sent: Sent) -> bool {
    unsafe {
        let earliest = pool
            .waiters
            .borrow()
            .iter()
            .filter(|(_, p)| p.receive)
            .map(|(id, _)| *id)
            .min();
        let Some(id) = earliest else { return false };
        let Some(p) = pool.waiters.borrow_mut().remove(&id) else {
            return false;
        };
        // Its own slot, sent or still to come, then finds it gone and moves on in turn.
        match pool.side {
            Side::App => {
                pool.table(|t| t.cancel(Side::App, id));
            }
            Side::Isolate => {
                pool.tell(Frame::SlotCancel(pool.index(), id));
            }
        }
        match lease(g, pool, slot, Some(sent)) {
            Ok(object) => {
                p.grant(g, object);
                true
            }
            Err(e) => {
                p.finish(g, Err(e));
                false
            }
        }
    }
}

unsafe fn decline(g: G, pool: &Rc<Pool>, slot: u32) {
    unsafe {
        if let Ok(Some(next)) = pool.table(|t| t.decline(Side::App, slot)) {
            dispatch(g, pool, next);
        }
    }
}

/// The isolate's pools: its end of each grant, in grant order.
pub(super) unsafe fn peers(g: G, isolate: u64, grants: &mut [SharedGrant]) -> Vec<Rc<Pool>> {
    unsafe {
        if grants.is_empty() {
            return Vec::new();
        }
        install_classes(g, false);
        grants
            .iter_mut()
            .enumerate()
            .filter_map(|(i, grant)| {
                let region = grant.region.take()?;
                let mut pool = Pool::new(
                    Side::Isolate,
                    i as u64,
                    grant.slots,
                    grant.slot_size,
                    g,
                    region,
                );
                pool.name = RefCell::new(grant.name.clone());
                pool.isolate.set(isolate);
                Some(Rc::new(pool))
            })
            .collect()
    }
}

/// The default export of `shared:<name>`, if the isolate has that pool.
pub(super) unsafe fn module_value(g: G, e: &Endpoint, key: &str) -> Option<u64> {
    unsafe {
        let name = key.strip_prefix("shared:")?;
        let pool = e
            .pools
            .borrow()
            .iter()
            .find(|p| *p.name.borrow() == name)
            .cloned()?;
        if let Some(o) = pool.object.get() {
            return Some(o);
        }
        let o = new_pool_object(g, pool.clone());
        redjs::ffi::redjs_protect(g, o);
        pool.object.set(Some(o));
        Some(o)
    }
}

pub(super) fn granted(e: &Endpoint, key: &str) -> bool {
    key.strip_prefix("shared:")
        .is_some_and(|name| e.pools.borrow().iter().any(|p| *p.name.borrow() == name))
}

/// The pools `isolator.create()` grants, claimed for its isolate from the moment the options name
/// them: no other `create()`, not even one a getter of the same options runs, can grant them too.
/// The claim ends with this, unless [`bind`] takes the pools.
pub(super) struct Claim {
    isolate: u64,
    pools: Vec<Rc<Pool>>,
    names: Vec<String>,
}

impl Claim {
    pub(super) fn new(isolate: u64) -> Self {
        Self {
            isolate,
            pools: Vec::new(),
            names: Vec::new(),
        }
    }

    /// Fails unless every pool is still claimed for this isolate and open: script that ran while
    /// the options were read may have closed one.
    pub(super) fn check(&self) -> Result<(), String> {
        for (i, (pool, name)) in self.pools.iter().zip(&self.names).enumerate() {
            if pool.granted.get() != Some((self.isolate, i as u32)) {
                return Err(format!("shared.{name} is granted to another isolate"));
            }
            if pool.ending.get() != Ending::Open {
                return Err(format!(
                    "shared.{name} was closed while the options were read"
                ));
            }
        }
        Ok(())
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        for (i, pool) in self.pools.iter().enumerate() {
            if pool.granted.get() == Some((self.isolate, i as u32)) {
                pool.granted.set(None);
            }
        }
    }
}

/// Binds the app's claimed pools to the isolate they are granted to, in grant order.
pub(super) fn bind(e: &Endpoint, mut claim: Claim, grants: &[SharedGrant]) {
    debug_assert_eq!(claim.isolate, e.id);
    let pools = std::mem::take(&mut claim.pools);
    for (i, pool) in pools.iter().enumerate() {
        debug_assert_eq!(pool.granted.get(), Some((e.id, i as u32)));
        if let Some(grant) = grants.get(i) {
            *pool.name.borrow_mut() = grant.name.clone();
        }
        *pool.isolate_name.borrow_mut() = e.name.clone();
    }
    *e.pools.borrow_mut() = pools;
}

/// Reads `shared` from `isolator.create()`'s options: the pools by name, checked against
/// `limits.shared`.
pub(super) unsafe fn options(
    g: G,
    isolate: u64,
    v: u64,
    limit: Option<u64>,
    level: &str,
    fail: &dyn Fn(&str, &str) -> u64,
) -> Result<(Claim, Vec<SharedGrant>), u64> {
    unsafe {
        if v == UNDEF {
            return Ok((Claim::new(isolate), Vec::new()));
        }
        if kind(g, v) != KIND_OBJECT {
            return Err(error_value(
                g,
                1,
                "shared must map names to SharedPool objects",
            ));
        }
        if !super::capabilities::support(level).shared {
            return Err(fail(
                "unsupported",
                &format!("The {level} level cannot share pools on this host"),
            ));
        }
        let limit = limit.unwrap_or(SHARED_DEFAULT);
        if limit > SHARED_MAX {
            return Err(fail(
                "denied",
                &format!(
                    "limits.shared is {limit} bytes, over the most a host allows, {SHARED_MAX}"
                ),
            ));
        }
        let c = Context::from_raw(g);
        let (mut claim, mut grants, mut total) = (Claim::new(isolate), Vec::new(), 0u64);
        for name in binding::keys_of(g, v)? {
            if name.is_empty()
                || name.len() > 64
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err(fail(
                    "denied",
                    &format!(
                        "Invalid pool name {name:?}: use 1 to 64 letters, digits, '-', '_' or '.'"
                    ),
                ));
            }
            let value = binding::prop(&c, v, &name)?;
            let Some(pool) = host_data::<PoolRef>(g, pool_class(), value).map(|p| p.0.clone())
            else {
                return Err(error_value(
                    g,
                    1,
                    &format!("shared.{name} must be a SharedPool"),
                ));
            };
            if pool.side != Side::App || pool.context != g as usize {
                return Err(fail(
                    "denied",
                    &format!("shared.{name} belongs to another context"),
                ));
            }
            if let Some((id, _)) = pool.granted.get() {
                return Err(fail(
                    "denied",
                    &format!(
                        "shared.{name} is already granted to isolate {id}; a pool is granted once"
                    ),
                ));
            }
            if claim.pools.iter().any(|p| Rc::ptr_eq(p, &pool)) {
                return Err(fail("denied", &format!("shared.{name} grants a pool this isolate already has under another name; a pool is granted once")));
            }
            if pool.ending.get() != Ending::Open {
                return Err(fail("denied", &format!("shared.{name} is closed")));
            }
            total = total.saturating_add(pool.mapped());
            if total > limit {
                return Err(fail("denied", &format!("The granted pools map {total} bytes, over limits.shared ({limit} bytes). Raise limits.shared, up to {SHARED_MAX}, or grant smaller pools.")));
            }
            grants.push(SharedGrant {
                name,
                slots: pool.slots,
                slot_size: pool.slot_size,
                region: pool.region.borrow().clone(),
            });
            pool.granted.set(Some((isolate, claim.pools.len() as u32)));
            claim.names.push(
                grants
                    .last()
                    .map(|g: &SharedGrant| g.name.clone())
                    .unwrap_or_default(),
            );
            claim.pools.push(pool);
        }
        Ok((claim, grants))
    }
}

/// A pool frame for `e`, the app's end or the isolate's. Anything the isolate's side may not do
/// ends it as crashed.
pub(super) unsafe fn deliver(g: G, e: &Endpoint, frame: Frame) {
    unsafe {
        if e.app {
            app_frame(g, e, frame);
        } else {
            isolate_frame(g, e, frame);
        }
    }
}

unsafe fn app_frame(g: G, e: &Endpoint, frame: Frame) {
    unsafe {
        let is_close = matches!(frame, Frame::PoolClose(_));
        let index = match &frame {
            Frame::SlotAcquire(p, _)
            | Frame::SlotReceive(p, _)
            | Frame::SlotCancel(p, _)
            | Frame::SlotSend(p, ..)
            | Frame::SlotRelease(p, _)
            | Frame::SlotDecline(p, _)
            | Frame::PoolClose(p) => *p,
            _ => return crash(e),
        };
        let Some(pool) = e.pools.borrow().get(index as usize).cloned() else {
            return crash(e);
        };
        if pool.granted.get() != Some((e.id, index)) {
            return crash(e);
        }
        let decided = pool.table(|t| match frame {
            Frame::SlotAcquire(_, r) => t.acquire(Side::Isolate, r),
            Frame::SlotReceive(_, r) => t.receive(Side::Isolate, r),
            Frame::SlotCancel(_, r) => {
                t.cancel(Side::Isolate, r);
                Ok(None)
            }
            Frame::SlotSend(_, slot, len, tag) => t.send(Side::Isolate, slot, Sent { len, tag }),
            Frame::SlotRelease(_, slot) => t.release(Side::Isolate, slot),
            Frame::SlotDecline(_, slot) => t.decline(Side::Isolate, slot),
            _ if t.closed() && !t.ended() => Ok(None),
            _ => Err(Refusal::Invalid),
        });
        match decided {
            Ok(Some(grant)) => dispatch(g, &pool, grant),
            Ok(None) if is_close => reclaim(g, &pool),
            Ok(None) | Err(Refusal::Closed | Refusal::Ended) => {}
            Err(Refusal::Invalid | Refusal::Full) => return crash(e),
        }
        settle_memory(&pool);
    }
}

fn crash(e: &Endpoint) {
    e.backend.terminate(Exit::Crashed);
}

unsafe fn isolate_frame(g: G, e: &Endpoint, frame: Frame) {
    unsafe {
        match frame {
            Frame::SlotLease(index, request, slot, sent) => {
                let Some(pool) = e.pools.borrow().get(index as usize).cloned() else {
                    return;
                };
                let pending = pool.waiters.borrow_mut().remove(&request);
                let sent = sent.map(|(len, tag)| Sent { len, tag });
                let usable = slot < pool.slots && pool.ending.get() == Ending::Open;
                let granted = match (pending, sent) {
                    (Some(p), sent) if usable => match lease(g, &pool, slot, sent) {
                        Ok(object) => {
                            p.grant(g, object);
                            true
                        }
                        Err(err) => {
                            p.finish(g, Err(err));
                            false
                        }
                    },
                    (Some(p), _) => {
                        p.closed(g);
                        false
                    }
                    (None, Some(sent)) if usable => hand_on(g, &pool, slot, sent),
                    (None, _) => false,
                };
                if !granted {
                    pool.tell(Frame::SlotDecline(index, slot));
                }
            }
            Frame::PoolClose(index) => {
                let Some(pool) = e.pools.borrow().get(index as usize).cloned() else {
                    return;
                };
                if stop(g, &pool) {
                    // Before the answer, so the app's unmapping is the last reference going.
                    pool.region.borrow_mut().take();
                    pool.tell(Frame::PoolClose(index));
                    pool.stopped.store(true, Ordering::Release);
                } else {
                    crash(e);
                }
            }
            _ => {}
        }
    }
}

/// The isolate's side lets go of a pool: waiters settle and every lease is revoked. False when a
/// lease could not be revoked.
unsafe fn stop(g: G, pool: &Pool) -> bool {
    unsafe {
        pool.ending.set(Ending::Closed);
        let waiting: Vec<_> = pool.waiters.borrow_mut().drain().map(|(_, p)| p).collect();
        for p in waiting {
            p.closed(g);
        }
        let leases: Vec<_> = pool.leases.borrow_mut().drain().map(|(_, l)| l).collect();
        let c = Context::from_raw(g);
        let mut revoked = true;
        for live in leases {
            live.settled.store(true, Ordering::Release);
            if let Some(buffer) = live.buffer.get() {
                revoked &= c.arraybuffer_revoke(Value(buffer)).is_ok();
            }
        }
        revoked
    }
}

/// The isolate's side goes away with its context: nothing more is sent, leases are revoked and
/// waiters let go.
pub(super) unsafe fn forget(e: &Endpoint) {
    unsafe {
        let g = e.context as G;
        for pool in e.pools.take() {
            pool.stopped.store(true, Ordering::Release);
            let waiting: Vec<_> = pool.waiters.borrow_mut().drain().map(|(_, p)| p).collect();
            for p in waiting {
                p.abandon(g);
            }
            let leases: Vec<_> = pool.leases.borrow_mut().drain().map(|(_, l)| l).collect();
            let c = Context::from_raw(g);
            for live in leases {
                live.settled.store(true, Ordering::Release);
                if let Some(buffer) = live.buffer.get() {
                    let _ = c.arraybuffer_revoke(Value(buffer));
                }
            }
            if let Some(o) = pool.object.take() {
                redjs::ffi::redjs_unprotect(g, o);
            }
        }
    }
}

/// The isolate ended: the app's waiters reject with its reason. Once its side has stopped (not
/// while a lingering VM thread may still run its script) its slots are free again.
pub(super) unsafe fn ended(g: G, e: &Endpoint, why: Exit, stopped: bool) {
    unsafe {
        let pools = e.pools.borrow().clone();
        for pool in pools {
            if !matches!(pool.ending.get(), Ending::Ended(_)) {
                let closed = pool.ending.get() == Ending::Closed;
                pool.ending.set(Ending::Ended(why));
                let waiting = pool.table(|t| t.end());
                for (side, request) in waiting {
                    let pending = (side == Side::App)
                        .then(|| pool.waiters.borrow_mut().remove(&request))
                        .flatten();
                    if let Some(p) = pending {
                        if closed {
                            p.closed(g);
                        } else {
                            p.finish(g, Err(ended_error(g, &pool, why)));
                        }
                    }
                }
                settle_ready(g, &pool, (!closed).then_some(why));
            }
            if stopped {
                reclaim(g, &pool);
            }
            settle_memory(&pool);
        }
    }
}

/// Bytes the pools granted to `e` map now.
pub(super) fn mapped(e: &Endpoint) -> u64 {
    e.pools.borrow().iter().map(|p| p.mapped()).sum()
}

#[cfg(sk_devtools)]
pub(super) fn describe(e: &Endpoint) -> crate::json::Json {
    use crate::json::Json;
    Json::arr(
        e.pools
            .borrow()
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let c = p.table(|t| t.counts());
                Json::obj(vec![
                    ("index", Json::n(i as f64)),
                    ("name", Json::s(p.name.borrow().as_str())),
                    ("slots", Json::n(f64::from(p.slots))),
                    ("slotSize", Json::n(p.slot_size as f64)),
                    ("mapped", Json::n(p.mapped() as f64)),
                    ("free", Json::n(f64::from(c.free))),
                    ("app", Json::n(f64::from(c.app + c.to_app))),
                    ("isolate", Json::n(f64::from(c.isolate + c.to_isolate))),
                    (
                        "state",
                        Json::s(match p.ending.get() {
                            Ending::Open => "open",
                            Ending::Closed => "closed",
                            Ending::Ended(_) => "ended",
                        }),
                    ),
                ])
            })
            .collect(),
    )
}

/// The `SharedPool` and `Slot` classes of context `g`: the app's pool can close; an isolate's not.
unsafe fn install_classes(g: G, app: bool) -> (u64, u64) {
    unsafe {
        let methods: &'static [(&str, u32, HostFn)] = if app {
            &[
                ("acquire", 0, pool_acquire),
                ("receive", 0, pool_receive),
                ("close", 0, pool_close),
            ]
        } else {
            &[("acquire", 0, pool_acquire), ("receive", 0, pool_receive)]
        };
        let pool = class(
            g,
            &ClassSpec {
                name: "SharedPool",
                arity: 1,
                construct: app.then_some(pool_construct as HostFn),
                parent_proto: 0,
                methods,
                getters: &[],
                accessors: &[],
            },
        );
        symbol_method(
            g,
            pool.proto,
            "asyncIterator",
            "[Symbol.asyncIterator]",
            pool_iterator,
        );
        to_string_tag(g, pool.proto, "SharedPool");
        let slot = class(
            g,
            &ClassSpec {
                name: "Slot",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[("send", 0, slot_send), ("release", 0, slot_release)],
                getters: &[
                    ("index", slot_index),
                    ("byteLength", slot_length),
                    ("tag", slot_tag),
                    ("bytes", slot_bytes),
                ],
                accessors: &[],
            },
        );
        to_string_tag(g, slot.proto, "Slot");
        (pool.ctor, slot.ctor)
    }
}

/// The app's `SharedPool` and `Slot`.
pub(super) unsafe fn install(g: G) -> (u64, u64) {
    unsafe { install_classes(g, true) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sk_runtime::JsRuntime;

    /// Runs `sharedPools[check]` from the isolator test app at `level`, in this test's runtime.
    fn run(level: &'static str, check: &'static str) -> String {
        sk_runtime::testing::on_js_thread(move || {
            JsRuntime::with(|rt| unsafe {
                let c = rt.ctx();
                let g = c.raw();
                let std = new_object(g, UNDEF);
                binding::install(g, std);
                c.global_set("iso", Value(get(g, std, "isolator"))).unwrap();
                let collect = c
                    .function("gc", 0, |g, _| {
                        Context::from_raw(g).gc();
                        UNDEF
                    })
                    .unwrap();
                c.global_set("__gc", collect).unwrap();
                c.eval(include_str!(
                    "../../../../../packages/test/apps/isolator/shared.js"
                ))
                .unwrap();
                let promise = c
                    .eval(&format!(
                        "(async () => {{ const {{ isolator, SharedPool }} = iso; \
                         const create = o => isolator.create({{ level: '{level}', ...o }}); \
                         return JSON.stringify(await sharedPools['{check}']({{ create, SharedPool, gc: __gc }})); }})()"
                    ))
                    .unwrap();
                settle(rt, &c, promise, &format!("{level} {check}"))
            })
        })
    }

    /// What `promise` resolves to, read as a string, pumping `rt` until it settles.
    fn settle(rt: &JsRuntime, c: &Context, promise: Value, what: &str) -> String {
        let promise = Root::new(c.raw(), promise.0);
        let until = Instant::now() + Duration::from_secs(120);
        loop {
            let (state, value) = c.promise_info(Value(promise.v)).unwrap();
            match state {
                1 => return c.read_string(value).unwrap(),
                2 => {
                    let (message, stack) = c.error_info(value);
                    panic!("{what}: {message}\n{stack}");
                }
                _ => {}
            }
            assert!(Instant::now() < until, "{what} did not settle");
            rt.pump(redjs::web::PUMP_MICROTASKS | redjs::web::PUMP_TIMERS);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn round_trips_reach_every_byte() {
        for level in ["vm", "realm"] {
            assert_eq!(run(level, "roundTrips"), "true");
        }
    }

    #[test]
    fn handing_over_a_slot_empties_every_view() {
        for level in ["vm", "realm"] {
            assert_eq!(run(level, "detach"), "true");
        }
    }

    #[test]
    fn waits_leave_timers_running_and_aborts_take_nothing() {
        for level in ["vm", "realm"] {
            assert_eq!(run(level, "waiting"), "true");
        }
    }

    #[test]
    fn a_receive_aborted_after_its_grant_keeps_send_order() {
        for level in ["vm", "realm"] {
            assert_eq!(run(level, "receiveOrder"), "true");
        }
    }

    #[test]
    fn an_ended_isolate_gives_back_its_slots() {
        for level in ["vm", "realm"] {
            assert_eq!(run(level, "exit"), "\"terminated\"");
        }
    }

    #[test]
    fn close_reaches_both_sides_and_unmaps_the_pool() {
        for level in ["vm", "realm"] {
            assert_eq!(run(level, "close"), "true");
        }
    }

    #[test]
    fn grants_are_checked_and_slots_stay_put() {
        for level in ["vm", "realm"] {
            assert_eq!(run(level, "grants"), "true");
        }
    }

    #[test]
    fn a_collected_lease_frees_its_slot() {
        assert_eq!(run("vm", "collected"), "true");
    }

    #[test]
    fn leases_do_not_count_toward_the_heap_limit() {
        assert_eq!(run("vm", "heapLimit"), "true");
    }

    #[test]
    fn a_native_function_that_runs_script_keeps_the_slot_it_reads() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| unsafe {
                let c = rt.ctx();
                let g = c.raw();
                let std = new_object(g, UNDEF);
                binding::install(g, std);
                crate::stdlib::binary::install(g, std);
                crate::stdlib::ffi::install(g, std);
                c.global_set("std", Value(std)).unwrap();
                let promise = c
                    .eval(
                        "(async () => { \
                           const { CRC32 } = std.binary; \
                           const pool = new std.isolator.SharedPool({ slots: 1, slotSize: 4096 }); \
                           const slot = await pool.acquire(); \
                           new Uint8Array(slot.bytes).set([49, 50, 51, 52, 53, 54, 55, 56, 57]); \
                           const tried = []; \
                           const releasing = () => ({ valueOf() { \
                             try { slot.release(); tried.push('released'); } catch (e) { tried.push(e.name); } \
                             return 0; } }); \
                           const crc = CRC32.compute(new Uint8Array(slot.bytes, 0, 9), releasing()); \
                           const point = std.ffi.struct([['x', 'u32']]).unpack(slot.bytes, releasing()); \
                           slot.release(); \
                           pool.close(); \
                           return JSON.stringify([crc.toString(16), point.x, tried]); \
                         })()",
                    )
                    .unwrap();
                let promise = Root::new(g, promise.0);
                let until = Instant::now() + Duration::from_secs(10);
                let out = loop {
                    match c.promise_info(Value(promise.v)).unwrap() {
                        (1, value) => break c.read_string(value).unwrap(),
                        (2, value) => panic!("{}", c.error_info(value).0),
                        _ => {}
                    }
                    assert!(Instant::now() < until);
                    rt.pump(redjs::web::PUMP_MICROTASKS | redjs::web::PUMP_TIMERS);
                };
                assert_eq!(
                    out,
                    r#"["cbf43926",875770417,["InvalidStateError","InvalidStateError"]]"#
                );
            })
        });
    }

    #[test]
    fn a_pool_reentrant_options_cannot_grant_twice() {
        for level in ["vm", "realm"] {
            assert_eq!(run(level, "reentrant"), "true");
        }
    }

    #[test]
    fn a_lease_the_isolate_loses_gives_its_slot_back() {
        assert_eq!(run("vm", "collectedInIsolate"), "true");
    }

    /// Runs `test` with an app endpoint for isolate `id`, an unstarted VM behind it, and `pool`
    /// granted to it; the endpoint is forgotten after.
    fn with_isolate(
        test: impl FnOnce(&JsRuntime, &Rc<Endpoint>, &vm::Vm, &Rc<Pool>) + Send + 'static,
    ) {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| unsafe {
                let c = rt.ctx();
                let std = new_object(c.raw(), UNDEF);
                binding::install(c.raw(), std);
                let id = u64::MAX - 3;
                let (e, vm) = endpoint(&c, id);
                let pool = granted_pool(&c, &e, 2);
                test(rt, &e, &vm, &pool);
                LIVE.with(|live| live.borrow_mut().remove(&id));
            })
        });
    }

    unsafe fn endpoint(c: &Context, id: u64) -> (Rc<Endpoint>, Arc<vm::Vm>) {
        unsafe {
            let g = c.raw();
            let budget = Arc::new(Budget::default());
            let vm = vm::Vm::new(id, c.id(), budget.clone(), None);
            let e = Endpoint::new(
                id,
                format!("isolate {id}"),
                vm.clone(),
                budget,
                Local::App(App {
                    partition: None,
                    object: Root::new(g, new_object(g, UNDEF)),
                    create: None,
                    exited: None,
                    expose: HashMap::new(),
                    modules: Vec::new(),
                    resolver: None,
                    #[cfg(sk_devtools)]
                    description: crate::json::Json::Null,
                }),
            );
            (e, vm)
        }
    }

    fn granted_pool(c: &Context, e: &Endpoint, slots: u32) -> Rc<Pool> {
        let region = Arc::new(Region::new(slots as usize * 4096).unwrap());
        // The key goes through JS as a number, so it stays small.
        let key = (1 << 40) + (u64::MAX - e.id);
        let pool = Rc::new(Pool::new(Side::App, key, slots, 4096, c.raw(), region));
        POOLS.with(|p| p.borrow_mut().insert(key, Rc::downgrade(&pool)));
        let mut claim = Claim::new(e.id);
        pool.granted.set(Some((e.id, 0)));
        claim.pools.push(pool.clone());
        claim.names.push("frames".into());
        bind(e, claim, &[]);
        pool
    }

    #[test]
    fn invalid_frames_from_the_isolate_end_it_as_crashed() {
        let isolate_holds: fn(&mut Table) = |t| {
            t.acquire(Side::Isolate, 1).unwrap().unwrap();
        };
        let cases: Vec<(fn(&mut Table), Frame)> = vec![
            (|_| {}, Frame::SlotSend(0, 0, 1, 0)),
            (|_| {}, Frame::SlotRelease(0, 7)),
            (|_| {}, Frame::SlotSend(1, 0, 1, 0)),
            (|_| {}, Frame::SlotDecline(0, 0)),
            (|_| {}, Frame::PoolClose(0)),
            (isolate_holds, Frame::SlotSend(0, 0, 4097, 0)),
            (
                |t| {
                    t.acquire(Side::App, 1).unwrap().unwrap();
                    t.acquire(Side::App, 2).unwrap().unwrap();
                    assert_eq!(t.acquire(Side::Isolate, 5), Ok(None));
                },
                Frame::SlotAcquire(0, 5),
            ),
            (
                |t| {
                    t.acquire(Side::App, 1).unwrap().unwrap();
                    t.acquire(Side::App, 2).unwrap().unwrap();
                    for r in 0..sk_isolate::PENDING_LIMIT as u64 {
                        assert_eq!(t.receive(Side::Isolate, r), Ok(None));
                    }
                },
                Frame::SlotAcquire(0, u64::MAX),
            ),
        ];
        for (case, (setup, frame)) in cases.into_iter().enumerate() {
            with_isolate(move |rt, e, vm, pool| unsafe {
                pool.table(setup);
                let before = pool.table(|t| t.counts());
                deliver(rt.ctx().raw(), e, frame);
                assert_eq!(vm.exit(), Some(Exit::Crashed), "case {case}");
                assert_eq!(pool.table(|t| t.counts()), before, "the table is untouched");
            });
        }
    }

    #[test]
    fn a_frame_from_an_isolate_the_pool_is_not_granted_to_ends_that_isolate() {
        with_isolate(|rt, e, vm, pool| unsafe {
            let c = &rt.ctx();
            pool.table(|t| t.acquire(Side::Isolate, 1).unwrap().unwrap());
            let other_id = e.id - 1;
            let (other, other_vm) = endpoint(c, other_id);
            *other.pools.borrow_mut() = vec![pool.clone()];
            deliver(c.raw(), &other, Frame::SlotRelease(0, 0));
            assert_eq!(other_vm.exit(), Some(Exit::Crashed));
            assert_eq!(vm.exit(), None, "the isolate the pool is granted to");
            assert_eq!(
                pool.table(|t| t.counts().isolate),
                1,
                "its slot stays its own"
            );
            LIVE.with(|live| live.borrow_mut().remove(&other_id));
        });
    }

    #[test]
    fn a_waiter_gets_a_slot_an_isolate_held_once_its_thread_stops() {
        with_isolate(|rt, e, _, pool| unsafe {
            let c = rt.ctx();
            let g = c.raw();
            pool.table(|t| {
                t.acquire(Side::Isolate, 1).unwrap().unwrap();
                t.acquire(Side::Isolate, 2).unwrap().unwrap();
            });
            ended(g, e, Exit::Timeout, false);
            let waiting = Root::new(g, request(g, pool, false, UNDEF, false).unwrap_or(UNDEF));
            rt.pump(redjs::web::PUMP_MICROTASKS);
            assert_eq!(
                c.promise_info(Value(waiting.v)).unwrap().0,
                0,
                "a lingering isolate keeps its slots"
            );
            ended(g, e, Exit::Timeout, true);
            rt.pump(redjs::web::PUMP_MICROTASKS);
            let (state, slot) = c.promise_info(Value(waiting.v)).unwrap();
            assert_eq!(state, 1, "the waiter got a slot");
            assert_eq!(pool.table(|t| t.counts().app), 1);
            let release = get(g, slot.0, "release");
            call(g, release, slot.0, &[]).ok().unwrap();
            close(g, pool);
        });
    }

    #[test]
    fn close_unmaps_the_region_once_the_last_lease_goes() {
        with_isolate(|rt, e, vm, pool| unsafe {
            let c = rt.ctx();
            let g = c.raw();
            let start = pool.region.borrow().as_ref().unwrap().as_ptr() as usize;
            let held = Root::new(g, request(g, pool, false, UNDEF, false).unwrap_or(UNDEF));
            rt.pump(redjs::web::PUMP_MICROTASKS);
            let (state, slot) = c.promise_info(Value(held.v)).unwrap();
            assert_eq!(state, 1);
            vm.terminate(Exit::Terminated);
            ended(g, e, Exit::Terminated, true);
            close(g, pool);
            assert!(
                sk_isolate::region::contains(start),
                "a lease keeps it mapped"
            );
            let release = get(g, slot.0, "release");
            call(g, release, slot.0, &[]).ok().unwrap();
            assert!(
                !sk_isolate::region::contains(start),
                "unmapped with the last lease"
            );
            assert_eq!(pool.mapped(), 0);
        });
    }

    /// The state of `promise` and, when it rejected, the error's name.
    unsafe fn outcome(c: &Context, promise: &Root) -> (u32, String) {
        unsafe {
            let (state, value) = c.promise_info(Value(promise.v)).unwrap();
            let name = if state == 2 {
                c.read_string(Value(get(c.raw(), value.0, "name")))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            (state, name)
        }
    }

    #[test]
    fn grants_not_yet_handed_out_settle_with_the_close_or_the_exit() {
        for exit in [false, true] {
            with_isolate(move |rt, e, _, pool| unsafe {
                let c = rt.ctx();
                let g = c.raw();
                c.global_set("pool", Value(new_pool_object(g, pool.clone())))
                    .unwrap();
                let (e, p) = (e.clone(), pool.clone());
                let end = c
                    .function("end", 0, move |g, _| {
                        if exit {
                            ended(g, &e, Exit::Terminated, false);
                        } else {
                            close(g, &p);
                        }
                        UNDEF
                    })
                    .unwrap();
                c.global_set("end", end).unwrap();
                // In one turn, as script does it: the grant is made, its hand-out still queued.
                let got = c.eval("(() => { const got = pool.acquire(); end(); return got; })()");
                let got = Root::new(g, got.unwrap().0);
                rt.pump(redjs::web::PUMP_MICROTASKS);
                let name = if exit {
                    "IsolateError"
                } else {
                    "InvalidStateError"
                };
                assert_eq!(outcome(&c, &got), (2, name.into()), "exit {exit}");
                assert_eq!(pool.table(|t| t.counts().app), 0, "its slot went back");
                close(g, pool);
                assert_eq!(pool.mapped(), 0, "the closed pool unmapped");
            });
        }
    }

    #[test]
    fn the_app_still_acquires_after_its_isolate_ends() {
        with_isolate(|rt, e, vm, pool| unsafe {
            let c = rt.ctx();
            let g = c.raw();
            vm.terminate(Exit::Terminated);
            ended(g, e, Exit::Terminated, true);
            let got = Root::new(g, request(g, pool, false, UNDEF, false).unwrap_or(UNDEF));
            rt.pump(redjs::web::PUMP_MICROTASKS);
            let (state, slot) = c.promise_info(Value(got.v)).unwrap();
            assert_eq!(state, 1, "the free slot is the app's");
            call(g, get(g, slot.0, "release"), slot.0, &[])
                .ok()
                .unwrap();
            close(g, pool);
            assert_eq!(pool.mapped(), 0, "close() unmaps it");
        });
    }

    #[test]
    fn a_pool_the_app_closed_stays_closed_when_its_isolate_ends() {
        with_isolate(|rt, e, vm, pool| unsafe {
            let c = rt.ctx();
            let g = c.raw();
            close(g, pool);
            vm.terminate(Exit::Terminated);
            ended(g, e, Exit::Terminated, true);
            let next = Root::new(g, request(g, pool, true, UNDEF, true).unwrap_or(UNDEF));
            let acquired = Root::new(g, request(g, pool, false, UNDEF, false).unwrap_or(UNDEF));
            rt.pump(redjs::web::PUMP_MICROTASKS);
            let (state, step) = c.promise_info(Value(next.v)).unwrap();
            assert_eq!(state, 1, "next() ends the loop");
            assert_eq!(get(g, step.0, "done"), TRUE);
            assert_eq!(outcome(&c, &acquired), (2, "InvalidStateError".into()));
        });
    }

    #[test]
    fn the_isolate_lets_go_of_a_closed_pool_before_it_answers() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| unsafe {
                let c = rt.ctx();
                let g = c.raw();
                let std = new_object(g, UNDEF);
                binding::install(g, std);
                c.global_set("iso", Value(get(g, std, "isolator"))).unwrap();
                let started = c
                    .eval(
                        "(async () => { const { isolator, SharedPool } = iso; \
                         globalThis.frames = new SharedPool({ slots: 1, slotSize: 4096 }); \
                         globalThis.isolate = await isolator.create({ level: 'vm', shared: { frames } }); \
                         isolate.define('plugin:p', 'import frames from \"shared:frames\"; export function slots() { return String(frames.slots) }'); \
                         const p = await isolate.import('plugin:p'); \
                         return await p.call('slots'); })()",
                    )
                    .unwrap();
                assert_eq!(settle(rt, &c, started, "start"), "1");
                let pool = this_pool(g, c.eval("frames").unwrap().0).ok().unwrap();
                let start = pool.region.borrow().as_ref().unwrap().as_ptr() as usize;
                c.eval("frames.close()").unwrap();
                assert_eq!(pool.mapped(), 0, "the app lets go at once");
                let until = Instant::now() + Duration::from_secs(10);
                while sk_isolate::region::contains(start) {
                    assert!(
                        Instant::now() < until,
                        "the isolate kept the closed pool mapped"
                    );
                    rt.pump(redjs::web::PUMP_MICROTASKS | redjs::web::PUMP_TIMERS);
                    std::thread::sleep(Duration::from_millis(1));
                }
                let done = c.eval("isolate.terminate().then(() => 'done')").unwrap();
                assert_eq!(settle(rt, &c, done, "terminate"), "done");
            })
        });
    }
}
