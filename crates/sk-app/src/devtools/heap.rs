//! JavaScript heap snapshots. The thread that runs the JavaScript only captures; packing, reading
//! and analysing happen on threads of their own.

use super::{sources, *};
use crate::stdlib::isolator;
use sk_devtools_client::heap::{pack, Filter, Graph};
use sk_devtools_proto::heap::{self as wire, Heap};
use sk_devtools_proto::request::Heap as Args;
use sk_runtime::redjs::{api::Context, heap_snapshot::HeapSnapshot, webapi::messaging};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Taking one more drops the oldest.
const KEPT: usize = 8;
const CHUNK: usize = 3 << 20;
/// The own properties that make an object an element of the DOM mirror: its host id and its tag.
const ELEMENT: (&str, &str) = ("__skId", "tag");

type Opened = Arc<OnceLock<Result<Arc<Graph>, String>>>;

struct Stored {
    meta: wire::Snapshot,
    packed: Arc<Vec<u8>>,
    opened: Opened,
}

/// A source whose VM remembers its snapshots' objects, with the connection of each capture.
struct Traced {
    source: String,
    epoch: u64,
    connections: Vec<Weak<()>>,
}

#[derive(Default)]
struct Store {
    next: u64,
    epochs: u64,
    stored: Vec<Stored>,
    traced: Vec<Traced>,
}
static STORE: Mutex<Store> = Mutex::new(Store {
    next: 0,
    epochs: 0,
    stored: Vec::new(),
    traced: Vec::new(),
});

fn store() -> std::sync::MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A snapshot on its way. Dropping it unanswered tells the caller that its source is gone.
pub(crate) struct Taking {
    reply: Option<Destination>,
    generation: u64,
    connection: Weak<()>,
    source: String,
    epoch: u64,
}
impl Taking {
    /// On the main thread, which also clears: what it asks of a source's thread arrives in order.
    fn new(source: String, reply: Destination, generation: u64, connection: Weak<()>) -> Self {
        let mut store = store();
        let epoch = match store.traced.iter_mut().find(|t| t.source == source) {
            Some(traced) => {
                traced.connections.push(connection.clone());
                traced.epoch
            }
            None => {
                store.epochs += 1;
                let epoch = store.epochs;
                store.traced.push(Traced {
                    source: source.clone(),
                    epoch,
                    connections: vec![connection.clone()],
                });
                epoch
            }
        };
        Self {
            reply: Some(reply),
            generation,
            connection,
            source,
            epoch,
        }
    }
    fn live(&self) -> bool {
        enabled() && self.generation == ACCEPT_GEN.load(Ordering::SeqCst)
    }
    pub(crate) fn finish(mut self, pause: Duration, packed: Result<Vec<u8>, String>) {
        let kept = match packed {
            _ if !self.live() => Err("the app revoked this devtools session".into()),
            Err(why) => Err(why),
            Ok(packed) => self.keep(pause, packed),
        };
        match kept {
            Err(why) => self.fail(why),
            Ok(meta) => {
                if let Some(reply) = self.reply.take() {
                    reply.send(ok(meta))
                }
            }
        }
    }
    fn fail(&mut self, why: String) {
        let Some(reply) = self.reply.take() else {
            return;
        };
        reply.send(err(why));
        let mut store = store();
        if let Some(traced) = store.traced.iter_mut().find(|t| t.epoch == self.epoch) {
            let own = |c: &Weak<()>| c.ptr_eq(&self.connection);
            if let Some(i) = traced.connections.iter().position(own) {
                traced.connections.swap_remove(i);
            }
            if traced.connections.is_empty() {
                abandon()
            }
        }
    }
    fn keep(&self, pause: Duration, packed: Vec<u8>) -> Result<wire::Snapshot, String> {
        let mut store = store();
        if self.connection.strong_count() == 0 {
            return Err("the connection closed before the snapshot was ready".into());
        }
        if store.traced.iter().all(|t| t.epoch != self.epoch) {
            return Err(
                "The snapshots of this source were cleared while this one was taken. Take it again."
                    .into(),
            );
        }
        store.next += 1;
        let meta = wire::Snapshot {
            id: store.next as f64,
            source: self.source.clone(),
            epoch: self.epoch as f64,
            taken_at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0., |d| d.as_secs_f64() * 1000.),
            pause_ms: pause.as_secs_f64() * 1000.,
            bytes: packed.len() as f64,
        };
        if store.stored.len() >= KEPT {
            store.stored.remove(0);
        }
        store.stored.push(Stored {
            meta: meta.clone(),
            packed: Arc::new(packed),
            opened: Opened::default(),
        });
        Ok(meta)
    }
}
impl Drop for Taking {
    fn drop(&mut self) {
        self.fail("Source unavailable. Refresh sources and select a live context.".into())
    }
}

/// Packs `snapshot` off the thread that took it.
fn pack_later(
    taking: Taking,
    pause: Duration,
    detached: Vec<(u32, String)>,
    snapshot: Result<HeapSnapshot, String>,
) {
    background(move || {
        let packed = snapshot.and_then(|s| pack(&detached, &s.json()).map_err(|e| e.to_string()));
        taking.finish(pause, packed)
    })
}

fn background(work: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("sk-devtools-heap".into())
        .spawn(work);
}

/// On the main thread, outside of JS.
pub(super) fn take(
    source: Option<String>,
    reply: Destination,
    generation: u64,
    connection: Weak<()>,
) {
    let source = source
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "main".into());
    let taking = Taking::new(source.clone(), reply, generation, connection);
    if source == "main" {
        let taken = JsRuntime::try_with(|rt| {
            let start = Instant::now();
            let snapshot = rt.ctx().heap_snapshot(Some(ELEMENT));
            let detached = snapshot.as_ref().map(detached).unwrap_or_default();
            (start.elapsed(), detached, snapshot)
        });
        if let Some((pause, detached, snapshot)) = taken {
            pack_later(taking, pause, detached, snapshot.map_err(|e| e.to_string()))
        }
    } else if let Some(worker) = sources::worker(&source) {
        messaging::run_on(worker, move |g| {
            if !taking.live() {
                return;
            }
            let start = Instant::now();
            // SAFETY: run_on invokes this closure on the owning worker under its VM lock.
            let snapshot = unsafe { Context::from_raw(g) }.heap_snapshot(None);
            pack_later(
                taking,
                start.elapsed(),
                vec![],
                snapshot.map_err(|e| e.to_string()),
            )
        });
    } else if let Some(id) = isolate(&source) {
        isolator::take_heap_snapshot(id, taking)
    }
}

fn isolate(source: &str) -> Option<u64> {
    source.strip_prefix("isolate:")?.parse().ok()
}

/// The elements the snapshot holds that no window shows. A freed one has lost its id.
fn detached(snapshot: &HeapSnapshot) -> Vec<(u32, String)> {
    snapshot
        .marks()
        .filter(|m| !m.label.is_empty() && !m.label.starts_with('#'))
        .filter(|m| !sk_tree::devtools::is_attached(m.value as u32))
        .map(|m| (m.node, m.label.to_owned()))
        .collect()
}

/// Has a source's VM forget the objects of its snapshots. On the main thread.
fn forget(source: &str) {
    if source == "main" {
        JsRuntime::try_with(|rt| rt.ctx().clear_heap_snapshots());
    } else if let Some(worker) = sources::worker(source) {
        messaging::run_on(worker, |g| {
            // SAFETY: run_on invokes this closure on the owning worker under its VM lock.
            unsafe { Context::from_raw(g) }.clear_heap_snapshots()
        });
    } else if let Some(id) = isolate(source) {
        isolator::forget_heap_snapshots(id)
    }
}

/// Drops every snapshot, or those of one source. On the main thread.
pub(super) fn clear(source: Option<&str>) -> usize {
    let (dropped, sources) = {
        let mut store = store();
        let of = |s: &str| source.is_none_or(|only| only.is_empty() || only == s);
        let before = store.stored.len();
        store.stored.retain(|s| !of(&s.meta.source));
        let (gone, kept) = std::mem::take(&mut store.traced)
            .into_iter()
            .partition::<Vec<_>, _>(|t| of(&t.source));
        store.traced = kept;
        (before - store.stored.len(), gone)
    };
    for traced in sources {
        forget(&traced.source)
    }
    dropped
}

static ABANDONED: AtomicBool = AtomicBool::new(false);

fn abandon() {
    ABANDONED.store(true, Ordering::Relaxed);
    signal_reads()
}

/// An inspector's connection ended: [`sweep`] drops what only it asked for. A script's snapshots
/// outlive its connections, as each `sk ctl` command makes a new one.
pub(super) fn inspector_gone(connection: &Weak<()>) {
    let mut store = store();
    for traced in &mut store.traced {
        traced.connections.retain(|c| !c.ptr_eq(connection));
    }
    if store.traced.iter().any(|t| t.connections.is_empty()) {
        abandon()
    }
}

/// On the main thread, before each command and when [`abandon`] asks for it.
pub(super) fn sweep() {
    if !ABANDONED.swap(false, Ordering::Relaxed) {
        return;
    }
    let sources: Vec<String> = store()
        .traced
        .iter()
        .filter(|t| t.connections.is_empty())
        .map(|t| t.source.clone())
        .collect();
    for source in sources {
        clear(Some(&source));
    }
}

/// Everything that needs no JavaScript thread.
pub(super) fn command(args: Args, reply: Destination) {
    if args.op.as_deref() == Some("read") {
        return reply.send(read(&args).map_or_else(err, ok));
    }
    background(move || reply.send(answer(&args).map_or_else(err, ok)))
}

fn find<T>(id: Option<f64>, get: impl FnOnce(&Stored) -> T) -> Result<T, String> {
    let store = store();
    match id {
        None => store.stored.last(),
        Some(id) => store.stored.iter().find(|s| s.meta.id == id),
    }
    .map(get)
    .ok_or_else(|| match id {
        Some(id) => format!("There is no heap snapshot {id}. `heap list` names the ones held."),
        None => "There is no heap snapshot. Take one with `heap take`.".into(),
    })
}

fn open(id: Option<f64>) -> Result<Arc<Graph>, String> {
    let (packed, opened) = find(id, |s| (s.packed.clone(), s.opened.clone()))?;
    opened
        .get_or_init(|| Graph::unpack(&packed).map(Arc::new))
        .clone()
}

fn read(args: &Args) -> Result<Heap, String> {
    let packed = find(args.snapshot, |s| s.packed.clone())?;
    let offset = args.offset.unwrap_or_default() as usize;
    let rest = packed
        .get(offset..)
        .ok_or("offset lies past the end of the snapshot")?;
    let chunk = &rest[..rest.len().min(CHUNK)];
    let next = offset + chunk.len();
    Ok(Heap::Chunk(wire::Chunk {
        data: sk_runtime::redjs::webapi::fsutil::b64_encode(chunk),
        next_offset: (next < packed.len()).then_some(next as f64),
    }))
}

fn answer(args: &Args) -> Result<Heap, String> {
    let limit = match args.limit {
        None => 50,
        Some(n) if (1. ..=1000.).contains(&n) => n as usize,
        Some(_) => return Err("limit must be between 1 and 1000".into()),
    };
    let base = || {
        let Some(id) = args.base else { return Ok(None) };
        let key = |s: &Stored| (s.meta.source.clone(), s.meta.epoch);
        if find(args.snapshot, key)? != find(Some(id), key)? {
            return Err(
                "The snapshots cannot be compared: they are of different sources, or the snapshots \
                 of this source were cleared in between."
                    .to_owned(),
            );
        }
        open(Some(id)).map(Some)
    };
    let detached = args.detached.unwrap_or(false);
    match args.op.as_deref().unwrap_or("list") {
        "list" => Ok(Heap::List(wire::List {
            snapshots: store().stored.iter().map(|s| s.meta.clone()).collect(),
        })),
        "summary" => {
            let graph = open(args.snapshot)?;
            let mut groups = match detached {
                true => graph.detached_groups(),
                false => graph.summary(base()?.as_deref()),
            };
            let total = groups.len() as f64;
            groups.truncate(limit);
            Ok(Heap::Summary(wire::Summary {
                objects: graph.objects() as f64,
                size: graph.size() as f64,
                total,
                groups,
            }))
        }
        "objects" => {
            let name = args.name.as_deref().ok_or("heap objects needs a `name`")?;
            let graph = open(args.snapshot)?;
            let base = base()?;
            let (objects, total) = graph.list(
                match &base {
                    _ if detached => Filter::Detached(name),
                    Some(base) => Filter::Added(name, base),
                    None => Filter::Class(name),
                },
                limit,
            );
            Ok(Heap::Objects(wire::Objects {
                total: total as f64,
                objects,
            }))
        }
        "retainers" => {
            let node = args.node.ok_or("heap retainers needs a `node`")?;
            open(args.snapshot)?
                .retainers(node as u32, limit.min(50))
                .map(Heap::Retainers)
                .ok_or_else(|| format!("the snapshot has no object {node}"))
        }
        "drop" => {
            let id = find(args.snapshot, |s| s.meta.id)?;
            store().stored.retain(|s| s.meta.id != id);
            Ok(Heap::Dropped(wire::Dropped { dropped: 1. }))
        }
        op => Err(format!(
            "unknown heap op `{op}`: use list, take, summary, objects, retainers, read, drop or clear"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_is_forgotten_once_nobody_waits_for_or_holds_its_snapshots() {
        let source = "worker:heap-test";
        let taking =
            |by: &Arc<()>| Taking::new(source.into(), Destination::unread(), 0, Arc::downgrade(by));
        let traced = || store().traced.iter().any(|t| t.source == source);
        let held = || {
            let store = store();
            store
                .stored
                .iter()
                .filter(|s| s.meta.source == source)
                .count()
        };
        let keep = |taking: &mut Taking| {
            taking.reply = None;
            taking.keep(Duration::ZERO, vec![1])
        };

        let (a, b) = (Arc::new(()), Arc::new(()));
        let mut first = taking(&a);
        let first = keep(&mut first).unwrap();
        drop(taking(&a));
        sweep();
        assert_eq!((traced(), held()), (true, 1));

        // It ends while a capture runs.
        let mut late = taking(&a);
        let gone = Arc::downgrade(&a);
        drop(a);
        inspector_gone(&gone);
        assert!(late.keep(Duration::ZERO, vec![1]).is_err());
        late.fail(String::new());
        sweep();
        assert_eq!((traced(), held()), (false, 0));

        drop(taking(&b));
        sweep();
        assert!(!traced());

        // Someone else clears while a capture runs.
        let mut cleared = taking(&b);
        clear(Some(source));
        let mut next = taking(&b);
        let next = keep(&mut next).unwrap();
        assert!(cleared.keep(Duration::ZERO, vec![1]).is_err());
        cleared.fail(String::new());
        sweep();
        assert_ne!(next.epoch, first.epoch);
        assert_eq!((traced(), held()), (true, 1));
        assert_eq!(clear(Some(source)), 1);
    }
}
