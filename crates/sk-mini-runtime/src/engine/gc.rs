use super::*;
use crate::aot::cell::NativeCell;
mod cleanup;
mod image;
mod incremental;
#[cfg(feature = "gc-profile")]
mod profile;
use std::collections::HashSet;
use std::time::{Duration, Instant};

pub(super) struct ActiveFrame {
    pub id: usize,
    pub ptr: *const V,
    pub p: V,
    pub managed: bool,
    pub map: usize,
}

#[derive(Default)]
struct MarkCycle {
    marks: Vec<bool>,
    work: Vec<V>,
    cursor: Option<(usize, usize)>,
    properties: Option<crate::aot::cell::PropertyCursor>,
    elapsed: Duration,
    start_allocated: usize,
    slices: usize,
    image_roots: usize,
    started: bool,
}

#[derive(Default)]
pub(super) struct Collector {
    #[cfg(feature = "gc-profile")]
    experiment: profile::Experiment,
    images: image::Images,
    pub in_gc: bool,
    pub pumping: bool,
    pub(super) finalizing: bool,
    pub(super) retired: Vec<usize>,
    cleanup: Option<bridge::Cleanup>,
    deferred: Vec<NativeCell>,
    pub cleanup_slices: usize,
    pub frames: Vec<ActiveFrame>,
    pub roots: Vec<V>,
    pub kept: HashSet<V>,
    pub checkpoint: bool,
    pub allocated: usize,
    pub threshold: usize,
    pub promoted: usize,
    pub resumes: usize,
    pub promoted_bytes: usize,
    pub mark_slices: usize,
    pub incremental: usize,
    pub rescans: usize,
    pub marking: bool,
    cycle: MarkCycle,
    poll_in: usize,
    slice_stress: bool,
    atomic: bool,
    whole_owner: bool,
    pub shaded: usize,
    pub total: Duration,
    pub longest: Duration,
    pub reclaimed: usize,
    pub peak_slots: usize,
    pub minors: usize,
    pub majors: usize,
    pub audio_majors: usize,
    pub minor_time: Duration,
    pub full_time: Duration,
    pub safepoints: usize,
    pub max_depth: usize,
    pub scanned: usize,
    pub possible: usize,
    pub old_scans: usize,
    stress: bool,
    every_guard: bool,
    full_only: bool,
    verify: bool,
    last_full_live: usize,
    since_full: usize,
    todo: Vec<V>,
    marked: Vec<bool>,
    reused: Vec<usize>,
    dirty: Vec<bool>,
    remembered: Vec<usize>,
    array_range: Option<(usize, std::ops::Range<usize>)>,
    weak_collections: HashSet<usize>,
    pub pauses: usize,
    pub forced: usize,
    pub peak_debt: usize,
    pub root_time: Duration,
    pub mark_time: Duration,
    pub remark_time: Duration,
    pub weak_time: Duration,
    pub sweep_time: Duration,
    pub cleanup_time: Duration,
    samples: Vec<u32>,
}

// Operations without a compiler safepoint must still have a hard allocation limit.
pub(super) const MAX_IMAGE_CELLS: usize = 6 * 1024 * 1024;
const PAUSE_WINDOW: usize = 65536;
const LARGE_ARRAY: usize = 4096;

impl Collector {
    pub(super) fn new() -> Self {
        let on = |s| std::env::var_os(s).is_some();
        Self {
            #[cfg(feature = "gc-profile")]
            experiment: profile::Experiment::new(),
            stress: on("SK_GC_STRESS"),
            every_guard: on("SK_GC_EVERY_GUARD"),
            full_only: on("SK_GC_FULL_ONLY"),
            atomic: on("SK_GC_ATOMIC"),
            whole_owner: on("SK_GC_WHOLE_OWNER"),
            slice_stress: on("SK_GC_SLICE_STRESS"),
            verify: on("SK_GC_VERIFY"),
            threshold: 768 * 1024,
            samples: if std::env::args().nth(1).as_deref() == Some("--inspect") {
                Vec::with_capacity(4096)
            } else {
                Vec::new()
            },
            ..Default::default()
        }
    }

    pub(super) fn percentiles(&self) -> [u32; 3] {
        let mut samples = self.samples.clone();
        samples.sort_unstable();
        [50, 95, 99].map(|p| {
            let rank = (samples.len() * p).div_ceil(100);
            samples.get(rank.saturating_sub(1)).copied().unwrap_or(0)
        })
    }

    pub(super) fn quarantined(&self) -> usize {
        self.retired.len()
    }

    pub(super) fn managed(&self) -> bool {
        self.frames.last().is_some_and(|frame| frame.managed)
    }
    pub(super) fn was_marked(&self, v: V) -> bool {
        (atoms::ATOMS..atoms::END).contains(&v)
            || idx(v).is_some_and(|i| self.marked.get(i) == Some(&true))
    }

    fn cancel_mark(&mut self) {
        self.marking = false;
        self.cycle.work.clear();
        self.cycle.cursor = None;
        self.cycle.properties = None;
    }

    fn reset_slot(&mut self, i: usize) {
        if i < self.marked.len() {
            self.marked[i] = false;
            self.dirty[i] = false;
        }
        if self.marking && i < self.cycle.marks.len() {
            self.cycle.marks[i] = false;
        }
    }

    pub(super) fn charge(&mut self, bytes: usize) {
        self.allocated = self.allocated.saturating_add(bytes);
        self.images.pending |= self.image_allocation_due();
    }

    pub(super) fn request_image_poll(&mut self) {
        self.images.pending = true;
    }

    pub(super) fn bytes(cell: &Cell) -> usize {
        let extra = match cell {
            Cell::Aot(cell) => cell.bytes(),
            Cell::Str(s) | Cell::Native(s) => s.capacity(),
            Cell::List(xs) => xs.capacity() * size_of::<V>(),
            Cell::Func(_, xs, _) => size_of::<Object>() + xs.capacity() * size_of::<V>(),
            Cell::Obj(_) => size_of::<Object>(),
            Cell::Host(_, _, props) if props.object.get().is_some() => size_of::<Object>(),
            Cell::Continue(c, false) => size_of_val(&*c.saved),
            Cell::Map(xs) => xs.capacity() * size_of::<(V, V)>(),
            _ => 0,
        };
        size_of::<Option<Cell>>() + extra
    }

    // Writes to survivors must be remembered even when promotion is delayed.
    pub(super) fn remember(&mut self, i: usize) {
        // A modified black object must be scanned again, including a partially read array.
        if self.marking && self.cycle.marks.get(i) == Some(&true) {
            self.cycle.marks[i] = false;
            self.cycle.work.push(BASE + i as V);
            if self.cycle.cursor.is_some_and(|(owner, _)| owner == i) {
                self.cycle.cursor = None;
                self.cycle.properties = None;
            }
            self.rescans += 1;
        }
        self.remember_old(i);
    }

    fn remember_old(&mut self, i: usize) {
        if self.marked.get(i) == Some(&true) && !self.dirty[i] {
            self.dirty[i] = true;
            self.remembered.push(i);
        }
    }

    fn remember_index(&mut self, i: usize, index: usize) {
        if self.marked.get(i) != Some(&true) || self.dirty[i] {
            return;
        }
        #[cfg(feature = "gc-profile")]
        if self.experiment.delay {
            self.remember_old(i);
            return;
        }
        // Bound bookkeeping to one span. Other owners use the ordinary dirty bit.
        match &mut self.array_range {
            None => self.array_range = Some((i, index..index + 1)),
            Some((owner, span)) if *owner == i => {
                span.start = span.start.min(index);
                span.end = span.end.max(index + 1);
            }
            _ => self.remember_old(i),
        }
    }
}

impl Vm {
    pub(crate) fn bind_wrapper(&mut self, host: V, wrapper: u64) {
        self.native_cells.wrappers.insert(host, wrapper);
        if let Some(i) = idx(host) {
            self.gc.remember(i);
        }
    }

    // A single replacement cannot move another edge behind the scan cursor.
    pub(crate) fn remember_element(&mut self, address: u64, value: u64) {
        let Some(i) = self.native_cells.handle(address).and_then(idx) else {
            return;
        };
        self.element_barrier(i, None, value);
    }

    fn element_barrier(&mut self, i: usize, index: Option<usize>, value: u64) {
        if self.gc.whole_owner || self.gc.cycle.work.len() > self.heap.len().max(65536) {
            self.gc.remember(i);
            return;
        }
        if let Some(index) = index {
            self.gc.remember_index(i, index);
        } else {
            self.gc.remember_old(i);
        }
        if self.gc.marking
            && self.gc.cycle.marks.get(i) == Some(&true)
            && let Some(v) = self.native_cells.handle(value)
            && let Some(child) = idx(v)
            && self.gc.cycle.marks.get(child) != Some(&true)
        {
            self.gc.cycle.work.push(v);
            self.gc.shaded += 1;
        }
    }

    pub(crate) fn array_store(
        &mut self,
        address: u64,
        index: usize,
        value: u64,
    ) -> Result<(), String> {
        let Some(i) = self.native_cells.live_index(address) else {
            return Err("Missing array.".into());
        };
        let Some(Cell::Aot(NativeCell::Array(a))) = &mut self.heap[i] else {
            return Err("Expected a writable native array.".into());
        };
        let before = a.bytes();
        a.put(index, value)?;
        self.gc.charge(a.bytes().saturating_sub(before));
        let large = a.len() >= LARGE_ARRAY;
        if self.gc.array_range.is_some() || self.gc.dirty.get(i) == Some(&true) {
            a.track_indexed_writes(false);
        }
        self.element_barrier(i, large.then_some(index), value);
        Ok(())
    }

    pub(crate) fn scoped_roots<R>(&mut self, roots: &[V], run: impl FnOnce(&mut Self) -> R) -> R {
        let base = self.gc.roots.len();
        self.gc.roots.extend(roots);
        let result = run(self);
        self.gc.roots.truncate(base);
        result
    }

    pub(crate) fn keep_results(&mut self, values: &[V]) {
        self.gc
            .roots
            .extend(values.iter().copied().filter(|&v| idx(v).is_some()));
    }

    pub(crate) fn array_callback(
        &mut self,
        callback: V,
        receiver: V,
        args: &[V],
        managed: bool,
    ) -> V {
        self.scoped_roots(args, |m| {
            m.dispatch_inner(callback, receiver, args, U, managed)
        })
    }

    #[cfg_attr(feature = "gc-profile", track_caller)]
    pub(super) fn alloc(&mut self, cell: Cell) -> V {
        self.gc.charge(Collector::bytes(&cell));
        let index = if let Some(i) = self.free.pop() {
            self.gc.reset_slot(i);
            self.gc.reused.push(i);
            self.heap[i] = Some(cell);
            i
        } else {
            if self.heap.len() >= MAX_IMAGE_CELLS
                || (self.heap.len() >= 1_000_000 && self.native_cells.active.is_null())
            {
                return self.fail("Object budget exceeded");
            }
            self.heap.push(Some(cell));
            self.gc.peak_slots = self.gc.peak_slots.max(self.heap.len());
            self.heap.len() - 1
        };
        if matches!(
            self.heap[index],
            Some(Cell::Aot(NativeCell::WeakCollection(_)))
        ) {
            self.gc.weak_collections.insert(index);
        }
        #[cfg(feature = "gc-profile")]
        if let Some(profile) = &mut self.gc.experiment.profile {
            profile.allocate(index, std::panic::Location::caller());
        }
        BASE + index as V
    }

    pub(super) fn publish_map(&mut self, map: usize) -> V {
        self.gc.frames.last_mut().unwrap().map = map;
        U
    }

    pub(super) fn guard(&mut self, map: usize) -> V {
        if self.budget == 0 {
            self.fail("Loop budget exhausted");
        } else {
            self.budget -= 1;
        }
        if self.failed() {
            return 0;
        }
        // The task pump commits a batch of native graph changes after running JS.
        // Defer ordinary collections until then, but keep long callbacks bounded.
        if self.gc.pumping
            && !self.gc.every_guard
            && !self.gc.slice_stress
            && self.gc.allocated < 4 * 1024 * 1024
            && !self.gc_requested()
        {
            return 1;
        }
        if (self.gc.marking
            || self.cleaning()
            || self.gc.allocated >= self.gc.threshold
            || self.gc.every_guard
            || self.gc_requested())
            && self.gc.managed()
            && !self.gc.finalizing
        {
            if self.gc.marking
                && self.gc.poll_in != 0
                && !self.gc_requested()
                && self.gc.allocated < 4 * 1024 * 1024
            {
                self.gc.poll_in -= 1;
            } else {
                self.publish_map(map);
                self.poll_gc(self.gc.every_guard);
            }
        }
        1
    }

    fn major_due(&self) -> bool {
        let gc = &self.gc;
        gc.full_only
            || gc.majors == 0
            || self.full_requested()
            || gc.since_full >= 31
            || gc.promoted >= (gc.last_full_live / 2).max(2048)
            || self.heap.len() - self.free.len() >= 950_000
            || gc.promoted_bytes >= 8 * 1024 * 1024
    }

    pub(super) fn gc_in_progress(&self) -> bool {
        self.gc.images.released || self.gc.marking || self.cleaning()
    }

    pub(crate) fn end_turn_gc(&mut self) {
        if self.depth == 0 && self.native_cells.active.is_null() && self.jobs.idle() {
            self.gc.kept.clear();
        }
        if self.gc_in_progress()
            || self.gc.stress
            || self.gc.allocated >= self.gc.threshold
            || self.gc_requested()
        {
            self.poll_gc(self.gc.stress);
        }
    }

    fn poll_gc(&mut self, force_full: bool) {
        if force_full
            || self.full_requested()
            || (self.gc.images.interrupted && self.native_cells.active.is_null())
        {
            self.collect(true);
        } else if self.cleaning() {
            self.cleanup_slice(Instant::now());
        } else if self.gc.marking {
            self.mark_slice(false);
        } else if !self.gc.images.released && !self.major_due() {
            self.collect(false);
        } else if self.gc.majors == 0
            || self.gc.every_guard
            || self.gc.atomic
            || self.gc.full_only
            || self.heap.len() - self.free.len() >= 950_000
        {
            self.collect(true);
        } else {
            if redjs::webapi::audio::busy(self.red_ctx()) {
                self.gc.audio_majors += 1;
            }
            self.begin_mark();
        }
    }

    fn roots(&mut self, todo: &mut Vec<V>) {
        todo.extend(&self.gc.images.roots);
        self.jobs.trace(todo);
        self.transient_roots(todo);
    }

    fn transient_roots(&mut self, todo: &mut Vec<V>) {
        self.native_cells.roots(todo);
        todo.push(self.global);
        todo.extend(&self.pending);
        todo.extend(self.thrown);
        todo.extend(&self.gc.roots);
        todo.extend(&self.gc.kept);
        if let Some((v, _, _)) = self.suspended {
            todo.push(v);
        }
        self.trace_pins(todo);
        todo.extend(self.builtins.values().copied());
        todo.extend(self.vars.values().copied());
        for active in &self.gc.frames {
            let f = &self.prog.funcs[&active.id];
            let map = &f.maps[active.map];
            self.gc.scanned += map.len();
            self.gc.possible += f.slots;
            todo.push(active.p);
            // SAFETY: execute owns the fixed-size Vec until this frame is popped.
            // Every caller has stopped writing its slots before entering the helper.
            let slots = unsafe { std::slice::from_raw_parts(active.ptr, f.slots) };
            todo.extend(map.iter().map(|&i| slots[i as usize]));
        }
    }

    fn header(&self, i: usize, todo: &mut Vec<V>) {
        if let Some(Cell::Aot(cell)) = &self.heap[i] {
            self.native_cells.trace_properties(cell.address(), todo);
            if let NativeCell::Object(words) = cell {
                todo.extend(
                    words
                        .narrow_edges()
                        .filter_map(|bits| self.native_cells.handle(bits)),
                );
            }
            if let NativeCell::Host(_, v) | NativeCell::Method(_, v) = cell {
                todo.push(*v);
            }
        }
        if matches!(self.heap[i], Some(Cell::Str(_))) {
            return;
        }
        let v = BASE + i as V;
        // The native handle and its image wrapper share one observable identity.
        if !matches!(self.heap[i], Some(Cell::Aot(_)))
            && let Some(&bits) = self.native_cells.wrappers.get(&v)
        {
            todo.extend(self.native_cells.handle(bits));
        }
        // DataView uses an ordinary object. Other buffer views have their own cell kind.
        if matches!(self.heap[i], Some(Cell::Obj(_) | Cell::Typed)) {
            self.bridge.buffers.trace(v, todo);
        }
        // Tracing an untouched host function must not materialize its property maps.
        if let Some(Cell::Host(_, _, props)) = &self.heap[i]
            && props.object.get().is_none()
        {
            todo.push(props.name);
            return;
        }
        if let Some(o) = self.props(v) {
            todo.extend(
                o.fields
                    .values()
                    .chain(o.private.values())
                    .chain(o.getters.values())
                    .chain(o.setters.values())
                    .copied(),
            );
            todo.extend(o.proto);
        }
    }

    fn children(&self, i: usize, todo: &mut Vec<V>) {
        self.header(i, todo);
        let Some(cell) = &self.heap[i] else { return };
        match cell {
            Cell::Aot(cell) => {
                self.native_cells.trace_dynamic(
                    cell.address(),
                    todo,
                    Default::default(),
                    usize::MAX,
                );
                self.native_cells.trace(cell.references(), todo);
            }
            Cell::Proxy(target, handler) => todo.extend([*target, *handler]),
            Cell::List(xs) | Cell::Func(_, xs, _) => todo.extend(xs),
            Cell::Promise(p) => p.trace(todo),
            Cell::PromiseFn(f) => f.trace(todo),
            Cell::Continue(c, _) => {
                todo.push(c.p);
                todo.extend(c.saved.iter().copied());
            }
            Cell::Iter(x, ..) => todo.push(*x),
            Cell::Map(map) => {
                for &(k, v) in map {
                    todo.extend([k, v]);
                }
            }
            _ => {}
        }
    }

    #[inline]
    fn needs_mark(&self, marked: &[bool], i: usize) -> bool {
        if marked.get(i) == Some(&true) {
            return false;
        }
        let valid = self.heap.get(i).is_some_and(Option::is_some);
        assert!(valid || !self.gc.verify, "Dangling handle {i}");
        valid
    }

    fn mark(&self, marked: &mut [bool], todo: &mut Vec<V>) {
        self.mark_strong(marked, todo);
        if !self.gc.weak_collections.is_empty() {
            self.mark_weak_values(marked, todo);
        }
    }

    fn mark_strong(&self, marked: &mut [bool], todo: &mut Vec<V>) {
        while let Some(v) = todo.pop() {
            let Some(i) = idx(v) else { continue };
            if !self.needs_mark(marked, i) {
                continue;
            }
            marked[i] = true;
            self.children(i, todo);
        }
    }

    fn mark_weak_values(&self, marked: &mut [bool], todo: &mut Vec<V>) {
        // A value becomes reachable only after both its map and key are live.
        // Values can in turn reveal further maps or keys.
        let mut pending = HashMap::<usize, Vec<V>>::new();
        let visit =
            |i: usize, live: &[bool], work: &mut Vec<V>, pending: &mut HashMap<usize, Vec<V>>| {
                let Some(Cell::Aot(NativeCell::WeakCollection(map))) = &self.heap[i] else {
                    return;
                };
                for [key, value] in map.ephemerons() {
                    let Some(v) = self.native_cells.handle(value) else {
                        continue;
                    };
                    let Some(key) = self.native_cells.handle(key).and_then(idx) else {
                        continue;
                    };
                    if live[key] {
                        work.push(v);
                    } else {
                        pending.entry(key).or_default().push(v);
                    }
                }
            };
        for &i in &self.gc.weak_collections {
            if marked[i] {
                visit(i, marked, todo, &mut pending);
            }
        }
        while let Some(v) = todo.pop() {
            let Some(i) = idx(v) else { continue };
            if !self.needs_mark(marked, i) {
                continue;
            }
            marked[i] = true;
            self.children(i, todo);
            if let Some(values) = pending.remove(&i) {
                todo.extend(values);
            }
            visit(i, marked, todo, &mut pending);
        }
    }

    fn check_safe(&mut self) {
        assert!(!self.gc.in_gc && !self.gc.finalizing);
        assert!(self.gc.frames.iter().all(|f| f.managed));
        let depth = self.checked_gc_depth();
        if depth > 0 {
            self.gc.safepoints += 1;
            self.gc.max_depth = self.gc.max_depth.max(depth);
        }
    }

    pub(crate) fn collect(&mut self, full: bool) {
        self.collect_at(full, Instant::now());
    }

    fn collect_at(&mut self, full: bool, start: Instant) {
        self.check_safe();
        let pending = self.gc.cleanup_time + self.gc.sweep_time;
        self.drain_cleanup();
        let drained = self.gc.cleanup_time + self.gc.sweep_time - pending;
        self.gc.forced += usize::from(self.gc.marking || self.gc.images.interrupted);
        self.gc.cancel_mark();
        let mut marked = std::mem::take(&mut self.gc.marked);
        marked.resize(self.heap.len(), false);
        let mut todo = std::mem::take(&mut self.gc.todo);
        self.roots(&mut todo);
        self.gc.root_time += start.elapsed().saturating_sub(drained);
        let mark_start = Instant::now();
        if full {
            marked.fill(false);
        } else {
            #[cfg(feature = "gc-profile")]
            self.scan_survivors(&mut marked, &mut todo);
            // A structural edit or an unindexed barrier supersedes the span.
            if let Some((i, span)) = &self.gc.array_range
                && !self.gc.dirty[*i]
                && let Some(Cell::Aot(cell)) = &self.heap[*i]
            {
                let edges = cell.references();
                let edges = &edges[span.start.min(edges.len())..span.end.min(edges.len())];
                self.native_cells.trace(edges, &mut todo);
                #[cfg(feature = "gc-profile")]
                {
                    self.gc.experiment.range_scans += 1;
                    self.gc.experiment.range_edges += edges.len();
                }
                self.gc.old_scans += 1;
            }
            self.gc.old_scans += self.gc.remembered.len();
            for &i in &self.gc.remembered {
                #[cfg(feature = "gc-profile")]
                if !marked[i] {
                    self.gc.old_scans -= 1;
                    continue;
                }
                self.children(i, &mut todo);
                // Inline barriers omit the index. Ask for it on the next store, but
                // leave bulk writers on the inline path after their second store.
                if !self.gc.whole_owner
                    && let Some(Cell::Aot(NativeCell::Array(a))) = &mut self.heap[i]
                    && a.len() >= LARGE_ARRAY
                {
                    a.track_indexed_writes(true);
                }
            }
            if self.gc.verify {
                let mut all = vec![false; self.heap.len()];
                let mut reference = Vec::new();
                for (i, &old) in marked.iter().enumerate() {
                    if old {
                        reference.push(BASE + i as V);
                    }
                }
                reference.extend_from_slice(&todo);
                self.mark(&mut all, &mut reference);
                self.mark(&mut marked, &mut todo);
                assert_eq!(
                    marked.iter().zip(&all).position(|(a, b)| a != b),
                    None,
                    "Missing write barrier"
                );
            }
        }
        self.mark_strong(&mut marked, &mut todo);
        self.gc.mark_time += mark_start.elapsed();
        if todo.capacity() < 65536 {
            self.gc.todo = todo;
        }
        self.sweep(marked, full, false);
        self.timing(start.elapsed(), full, Duration::ZERO);
    }

    fn sweep(&mut self, mut marked: Vec<bool>, full: bool, sliced: bool) {
        let before = self.heap.len() - self.free.len();
        self.gc.in_gc = true;
        let weak_start = Instant::now();
        if !self.gc.weak_collections.is_empty() {
            self.mark_weak_values(&mut marked, &mut Vec::new());
        }
        #[cfg(feature = "gc-profile")]
        self.sample_survival(&marked, full);
        self.gc.weak_collections.retain(|&i| {
            if !marked[i] {
                return false;
            }
            if let Some(Cell::Aot(NativeCell::WeakCollection(map))) = &mut self.heap[i] {
                map.sweep(|key| {
                    self.native_cells
                        .handle(key)
                        .and_then(idx)
                        .is_some_and(|k| marked[k])
                });
            }
            true
        });
        self.native_cells.sweep_finalizers(
            |v| idx(v).is_some_and(|i| marked[i]),
            |owner| self.jobs.cleanup(owner),
        );
        self.gc.weak_time += weak_start.elapsed();
        let sweep_start = Instant::now();
        // Both keys and values are borrowed until the next collection.
        self.native_cells.host_strings.clear();
        #[cfg(feature = "gc-profile")]
        self.finish_survivors(&marked, full);
        if full {
            for (i, c) in self.heap.iter().enumerate() {
                if !marked[i] && c.is_some() {
                    self.gc.retired.push(i);
                }
            }
        } else {
            // The dirty bitmap ends at the previous sweep. All slots appended since are young.
            let appended = self.gc.dirty.len()..self.heap.len();
            for i in self.gc.reused.iter().copied().chain(appended) {
                if marked[i] {
                    #[cfg(feature = "gc-profile")]
                    if self.gc.experiment.delay {
                        self.gc.experiment.survivors.push(i);
                        continue;
                    }
                    self.gc.promoted += 1;
                    let cell = self.heap[i].as_ref().unwrap();
                    self.gc.promoted_bytes += Collector::bytes(cell);
                    if matches!(cell, Cell::Obj(_)) {
                        self.gc.promoted_bytes += self.bridge.buffers.owner_bytes(BASE + i as V);
                    }
                } else {
                    self.gc.retired.push(i);
                }
            }
        }
        let finalizers = self.red_sweep(&marked, full);
        // Cap the temporary storage retained by a single sweep.
        const MAX_DEFERRED: usize = 16384;
        if sliced {
            self.gc
                .deferred
                .reserve(self.gc.retired.len().min(MAX_DEFERRED));
        }
        for &i in &self.gc.retired {
            if let Some(Cell::Aot(cell)) = self.heap[i].take() {
                if let NativeCell::Host(_, handle) | NativeCell::Method(_, handle) = &cell
                    && self.native_cells.wrappers.get(handle) == Some(&cell.address())
                {
                    self.native_cells.wrappers.remove(handle);
                }
                if let NativeCell::Symbol(words) = &cell {
                    self.native_cells.symbols.remove(&(words[9] as u32));
                }
                self.native_cells.detach(cell.address());
                if sliced && self.gc.deferred.len() < MAX_DEFERRED {
                    self.gc.deferred.push(cell);
                } else {
                    self.native_cells.retire(cell.address());
                }
            }
        }
        let after = before - self.gc.retired.len();
        self.gc.reclaimed += before - after;
        self.gc.peak_debt = self
            .gc
            .peak_debt
            .max(self.gc.allocated.saturating_sub(self.gc.threshold));
        self.gc.allocated = 0;
        self.gc.images.pending = self.gc.every_guard;
        if self.native_cells.active.is_null() {
            self.gc.images.released = false;
            self.gc.images.interrupted = false;
        }
        self.gc.images.host_pass = false;
        self.gc.reused.clear();
        self.gc.array_range = None;
        for &i in &self.gc.remembered {
            self.gc.dirty[i] = false;
        }
        #[cfg(feature = "gc-profile")]
        self.gc
            .experiment
            .carry_writes(&mut self.gc.remembered, &marked);
        self.gc.remembered.clear();
        if full {
            self.gc.majors += 1;
            self.gc.promoted = 0;
            self.gc.promoted_bytes = 0;
            self.gc.since_full = 0;
            self.gc.last_full_live = after;
            self.gc.threshold =
                (after * size_of::<Option<Cell>>() / 2).clamp(768 * 1024, 2 * 1024 * 1024);
        } else {
            self.gc.minors += 1;
            self.gc.since_full += 1;
        }
        self.gc.dirty.resize(self.heap.len(), false);
        if self.gc.verify {
            assert!(marked
                .iter()
                .zip(&self.heap)
                .all(|(&live, cell)| live == cell.is_some()));
        }
        self.gc.marked = marked;
        self.gc.in_gc = false;
        self.gc.sweep_time += sweep_start.elapsed();
        self.gc.cleanup = Some(finalizers.into_cleanup());
        if sliced {
            self.reclaim_batch(false);
        } else {
            self.drain_cleanup();
            if full {
                let trim = Instant::now();
                self.trim_heap(after);
                self.gc.sweep_time += trim.elapsed();
            }
        }
    }

    fn trim_heap(&mut self, after: usize) {
        if self.heap.len() > 2 * after + 2048 {
            while self.heap.last().is_some_and(Option::is_none) {
                self.heap.pop();
            }
            self.free.retain(|i| *i < self.heap.len());
            if self.heap.capacity() > self.heap.len() * 3 {
                self.heap.shrink_to(self.heap.len() + 1024);
            }
            self.gc.images.trim(self.heap.len());
            self.gc.marked.truncate(self.heap.len());
            self.gc.dirty.truncate(self.heap.len());
        }
        for slots in [
            &mut self.free,
            &mut self.gc.retired,
            &mut self.gc.reused,
            &mut self.gc.remembered,
        ] {
            let reserve = slots.len() + 1024;
            if slots.capacity() > 2 * reserve {
                slots.shrink_to(reserve);
            }
        }
        self.native_cells.trim();
    }

    fn timing(&mut self, elapsed: Duration, full: bool, previous: Duration) {
        self.pause(elapsed, full);
        self.record_gc(full, elapsed + previous);
    }

    fn pause(&mut self, elapsed: Duration, full: bool) {
        self.gc.pauses += 1;
        self.gc.total += elapsed;
        if full {
            self.gc.full_time += elapsed;
        } else {
            self.gc.minor_time += elapsed;
        }
        self.gc.longest = self.gc.longest.max(elapsed);
        if self.gc.samples.capacity() != 0 {
            let us = elapsed.as_micros() as u32;
            if self.gc.samples.len() < PAUSE_WINDOW {
                self.gc.samples.push(us);
            } else {
                let i = (self.gc.pauses - 1) % PAUSE_WINDOW;
                self.gc.samples[i] = us;
            }
        }
    }
}

#[cfg(test)]
impl Vm {
    pub(crate) fn collect_incremental(&mut self) {
        self.begin_mark();
        self.mark_slice(true);
    }

    pub(crate) fn pause_native_scan(&mut self, address: u64) {
        let owner = self.native_cells.handle(address).and_then(idx).unwrap();
        self.gc.slice_stress = true;
        self.gc.verify = true;
        self.begin_mark();
        while self.gc.marking && !self.gc.cycle.cursor.is_some_and(|(i, _)| i == owner) {
            self.mark_slice(false);
        }
        assert!(self.gc.marking);
        self.gc.rescans = 0;
        self.gc.shaded = 0;
    }

    pub(crate) fn finish_native_scan(&mut self) {
        self.mark_slice(true);
        assert!(self.gc.rescans + self.gc.shaded > 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_vm() -> Vm {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        vm.gc.verify = true;
        vm.gc.slice_stress = true;
        vm
    }

    #[test]
    fn minor_scans_current_elements_and_discards_overwritten_edges() {
        let mut vm = test_vm();
        vm.gc.whole_owner = false;
        let [a, b] = [8192, 4096].map(|n| {
            vm.alloc_native(NativeCell::array_with_length(n).unwrap())
                .unwrap()
        });
        vm.collect(true);
        let [gone, first, last, other] = ["gone", "first", "last", "other"]
            .map(|s| vm.alloc_image_cell(NativeCell::string(s)).unwrap());
        vm.array_store(a.bits, 8191, gone).unwrap();
        vm.array_store(a.bits, 8192, last).unwrap();
        vm.array_store(a.bits, 8188, first).unwrap();
        vm.array_store(a.bits, 8191, 0).unwrap();
        vm.array_store(b.bits, 100, other).unwrap();
        vm.collect(false);
        assert!(vm.gc.array_range.is_none());
        assert!(vm.native_cell(gone).is_none());
        vm.collect(false);
        for value in [first, last, other] {
            assert!(vm.native_cell(value).is_some());
        }
        drop((a, b));
        vm.collect(true);
        for value in [first, last, other] {
            assert!(vm.native_cell(value).is_none());
        }
    }

    #[test]
    fn unindexed_and_structural_array_writes_supersede_a_partial_scan() {
        let mut vm = test_vm();
        vm.gc.whole_owner = false;
        let a = vm
            .alloc_native(NativeCell::array_with_length(8192).unwrap())
            .unwrap();
        vm.collect(true);
        let i = idx(vm.native_cells.handle(a.bits).unwrap()).unwrap();
        for inline in [true, false] {
            let [left, right] =
                ["left", "right"].map(|s| vm.alloc_image_cell(NativeCell::string(s)).unwrap());
            vm.array_store(a.bits, 8191, right).unwrap();
            if inline {
                let Some(Cell::Aot(NativeCell::Array(array))) = &mut vm.heap[i] else {
                    unreachable!()
                };
                array.put(0, left).unwrap();
                vm.remember_element(a.bits, left);
            } else {
                let Some(NativeCell::Array(array)) = vm.native_cell_mut(a.bits) else {
                    unreachable!()
                };
                array.put(1, left).unwrap();
            }
            assert!(vm.gc.dirty[i]);
            vm.collect(false);
            assert!(vm.native_cell(left).is_some() && vm.native_cell(right).is_some());
        }
        vm.array_store(a.bits, 12000, 0).unwrap();
        drop(a);
        vm.collect(true);
        assert!(vm.gc.array_range.is_none());
        let reused = vm.array(Vec::new());
        vm.scoped_roots(&[reused], |vm| vm.collect(false));
    }

    #[test]
    fn incremental_array_stores_make_progress_under_continuous_writes() {
        let mut vm = test_vm();
        vm.gc.whole_owner = false;
        let array = vm
            .alloc_native(NativeCell::array_with_length(16384).unwrap())
            .unwrap();
        vm.collect(true);
        vm.pause_native_scan(array.bits);
        let mut value = 0;
        for _ in 0..1024 {
            value = vm.alloc_image_cell(NativeCell::string("new")).unwrap();
            vm.array_store(array.bits, 0, value).unwrap();
            vm.mark_slice(false);
            if !vm.gc.marking {
                break;
            }
        }
        assert!(!vm.gc.marking);
        assert!(vm.gc.shaded > 1);
        assert_eq!((vm.gc.rescans, vm.gc.forced), (0, 0));
        vm.collect(true);
        assert!(vm.native_cell(value).is_some());
        drop(array);
        vm.collect(true);
        assert!(vm.native_cell(value).is_none());
    }

    #[test]
    fn allocation_pressure_finishes_with_late_roots_and_records_debt() {
        let mut vm = test_vm();
        vm.gc.samples = Vec::with_capacity(4096);
        let owner = vm.array(vec![U; 8192]);
        vm.scoped_roots(&[owner], |vm| {
            vm.begin_mark();
            assert!(vm.gc.marking);
            let late = vm.array(vec![owner]);
            vm.gc.charge(4 * 1024 * 1024);
            vm.scoped_roots(&[late], |vm| vm.mark_slice(false));
            assert!(!vm.gc.marking && vm.gc.was_marked(late));
            assert_eq!(vm.gc.forced, 1);
            assert!(vm.gc.peak_debt > 0);
            let [p50, p95, p99] = vm.gc.percentiles();
            assert!(p50 <= p95 && p95 <= p99 && p99 as u128 <= vm.gc.longest.as_micros());
            assert_eq!(vm.gc.samples.len(), vm.gc.pauses);
        });
    }

    #[test]
    fn paused_clock_advances_queued_roots_and_reclaims_quarantined_slots() {
        let mut vm = test_vm();
        vm.simulated = true;
        let dead: Vec<_> = (0..1600)
            .map(|_| vm.alloc_image_cell(NativeCell::string("gone")).unwrap())
            .collect();
        let settled = vm.promise_resolve(U);
        let mut last = U;
        for _ in 0..4096 {
            last = vm.promise_then(settled, U, U);
        }
        vm.begin_mark();
        assert!(vm.gc.marking && vm.gc.cycle.work.len() <= 128);
        let late = vm.promise_then(settled, U, U);
        let now = vm.now;
        for _ in 0..2048 {
            if !vm.gc.marking {
                break;
            }
            vm.tick(now);
        }
        assert!(vm.cleaning());
        assert_eq!(vm.now, now);
        assert!(vm.gc.was_marked(last) && vm.gc.was_marked(late));
        assert!(dead.iter().all(|&bits| vm.native_cell(bits).is_none()));
        let retired = vm.gc.retired.clone();
        let fresh = vm.array(Vec::new());
        assert!(!retired.contains(&idx(fresh).unwrap()));
        assert!(vm.active());
        while vm.cleaning() {
            vm.tick(now);
        }
        assert!(vm.gc.cleanup_slices >= 2);
        assert!(vm.gc.retired.is_empty());
        assert!(retired.contains(&idx(vm.array(Vec::new())).unwrap()));
    }

    #[test]
    fn promise_all_traces_partial_results_until_settlement() {
        let mut vm = test_vm();
        let first = vm.string("first".into());
        let last = vm.promise_new();
        let input = vm.array(vec![first, last]);
        let group = vm.aggregate("Promise.all", input);
        vm.scoped_roots(&[group, last], |vm| {
            vm.drain_jobs();
            vm.collect(true);
            assert_eq!(vm.promise_state(group), None);
            assert_eq!(vm.str_ref(first), Some("first"));
            let second = vm.string("second".into());
            vm.promise_settle(last, false, second);
            vm.drain_jobs();
            vm.collect(false);
            vm.collect_incremental();
            let result = vm.promise_state(group).unwrap().unwrap();
            assert_eq!(vm.items(result).unwrap(), &[first, second]);
            assert_eq!(vm.str_ref(second), Some("second"));
        });
    }

    #[test]
    fn host_function_properties_are_lazy_and_trace_only_the_current_name() {
        let mut vm = test_vm();
        let name = vm.string("callback".into());
        let function = vm.alloc(Cell::host(0, 0, name, 2));
        vm.scoped_roots(&[function], |vm| {
            vm.collect(true);
            assert!(
                matches!(vm.cell(function), Some(Cell::Host(_, _, p)) if p.object.get().is_none())
            );
            assert_eq!(vm.str_ref(name), Some("callback"));
            assert_eq!(vm.host_descriptor(function, "name"), Some((name, 4, None)));
            assert_eq!(
                vm.host_descriptor(function, "length"),
                Some((num(2.), 4, None))
            );
            assert!(vm.host_keys(function, false).is_empty());

            let renamed = vm.string("renamed".into());
            vm.define_data(function, "name", renamed, 0);
            vm.collect(false);
            vm.collect_incremental();
            assert!(vm.cell(name).is_none());
            assert_eq!(
                vm.host_descriptor(function, "name"),
                Some((renamed, 7, None))
            );
            assert_eq!(vm.str_ref(renamed), Some("renamed"));
        });
    }

    #[test]
    fn sequence_iterators_keep_the_source_live_until_exhaustion() {
        let mut vm = test_vm();
        let list = vm.array(vec![num(12.)]);
        let [keys, values, entries] =
            ["keys", "values", "entries"].map(|key| vm.sequence(list, key, &[]));
        vm.scoped_roots(&[keys, values, entries], |vm| {
            vm.collect(true);
            assert_eq!(vm.iterator_next(keys), Some(Some(num(0.))));
            assert_eq!(vm.iterator_next(values), Some(Some(num(12.))));
            let first = vm.iterator_next(entries).unwrap().unwrap();
            assert_eq!(vm.items(first).unwrap(), &[num(0.), num(12.)]);
            vm.mutate_items(list, |items| items.push(num(34.)));
            let next = vm.get(entries, "next");
            let record = vm.call(next, entries, &[]);
            let pair = vm.get(record, "value");
            assert_eq!(vm.items(pair).unwrap(), &[num(1.), num(34.)]);
            assert_eq!(vm.iterator_next(entries), Some(None));
            vm.mutate_items(list, |items| items.push(num(56.)));
            assert_eq!(vm.iterator_next(entries), Some(None));
        });
    }

    #[test]
    fn minor_follows_new_edges_from_old_owners_and_full_reclaims_cycles() {
        let mut vm = test_vm();
        let owner = vm.array(Vec::new());
        vm.scoped_roots(&[owner], |vm| {
            vm.collect(true);
            let child = vm.alloc(Cell::Map(vec![(owner, owner)]));
            vm.mutate_cell(owner, |cell| match cell {
                Cell::List(items) => items.push(child),
                _ => panic!("expected an array"),
            })
            .unwrap();
            vm.collect(false);
            assert!(vm.gc.was_marked(child));
            assert!(matches!(vm.cell(child), Some(Cell::Map(_))));
        });
        vm.collect(true);
        assert!(vm.cell(owner).is_none());
    }

    #[test]
    fn writing_to_a_partly_scanned_list_restarts_the_scan() {
        let mut vm = test_vm();
        let owner = vm.array(vec![U; 8192]);
        vm.scoped_roots(&[owner], |vm| {
            vm.begin_mark();
            while vm.gc.marking
                && !vm
                    .gc
                    .cycle
                    .cursor
                    .is_some_and(|(i, _)| Some(i) == idx(owner))
            {
                vm.mark_slice(false);
            }
            assert!(vm.gc.marking);
            let child = vm.string("new child".into());
            vm.mutate_cell(owner, |cell| match cell {
                Cell::List(items) => items[0] = child,
                _ => panic!("expected an array"),
            })
            .unwrap();
            assert!(vm.gc.cycle.cursor.is_none());
            vm.mark_slice(true);
            assert!(vm.gc.was_marked(child));
        });
    }

    #[test]
    fn array_and_map_methods_charge_their_backing_storage() {
        let mut vm = test_vm();
        let list = vm.array(Vec::new());
        let map = vm.alloc(Cell::Map(Vec::new()));
        for owner in [list, map] {
            let before = vm.gc.allocated;
            let initial = Collector::bytes(vm.cell(owner).unwrap());
            if owner == list {
                vm.sequence(owner, "push", &[U; 128]);
            } else {
                vm.map_call("set", owner, &[U, U]);
            }
            let growth = Collector::bytes(vm.cell(owner).unwrap()) - initial;
            assert!(growth > 0);
            assert_eq!(vm.gc.allocated, before + growth);
        }
    }

    #[test]
    fn only_capacity_growth_is_charged_after_a_container_edit() {
        let mut vm = test_vm();
        let list = vm.array(Vec::new());
        let map = vm.alloc(Cell::Map(Vec::new()));
        for owner in [list, map] {
            let before = vm.gc.allocated;
            let growth = vm
                .mutate_cell(owner, |cell| match cell {
                    Cell::List(xs) => {
                        xs.push(U);
                        xs.capacity() * size_of::<V>()
                    }
                    Cell::Map(xs) => {
                        xs.push((U, U));
                        xs.capacity() * size_of::<(V, V)>()
                    }
                    _ => unreachable!(),
                })
                .unwrap();
            assert!(growth > 0);
            assert_eq!(vm.gc.allocated, before + growth);
            vm.mutate_cell(owner, |cell| match cell {
                Cell::List(xs) => xs[0] = list,
                Cell::Map(xs) => xs[0].1 = list,
                _ => unreachable!(),
            })
            .unwrap();
            assert_eq!(vm.gc.allocated, before + growth);
        }
    }

    #[test]
    fn a_large_late_root_is_scanned_across_slices_before_sweeping() {
        let mut vm = test_vm();
        let first = vm.array(vec![U; 8192]);
        let child = vm.string("reachable only from late root".into());
        let late = vm.array(vec![child; 16384]);
        vm.scoped_roots(&[first], |vm| {
            vm.begin_mark();
            assert!(vm.gc.marking);
            vm.scoped_roots(&[late], |vm| {
                while vm.gc.marking
                    && !vm
                        .gc
                        .cycle
                        .cursor
                        .is_some_and(|(i, _)| Some(i) == idx(late))
                {
                    vm.mark_slice(false);
                }
                assert!(vm.gc.marking, "late root must yield before sweeping");
                vm.mark_slice(true);
                assert!(vm.gc.was_marked(child));
            });
        });
    }

    #[test]
    fn incremental_finish_includes_roots_added_between_slices() {
        let mut vm = test_vm();
        let first = vm.array(vec![U; 8192]);
        vm.scoped_roots(&[first], |vm| {
            vm.begin_mark();
            assert!(vm.gc.marking);
            let late = vm.string("late".into());
            vm.scoped_roots(&[late], |vm| vm.mark_slice(true));
            assert!(vm.gc.was_marked(late));
            vm.collect(true);
            assert!(vm.cell(late).is_none());
        });
    }

    #[test]
    fn host_string_wrappers_are_reused_only_until_collection() {
        let mut vm = test_vm();
        let text = vm.string("coast".into());
        vm.scoped_roots(&[text], |vm| {
            let first = vm.host_primitive(text).unwrap().unwrap();
            assert_eq!(vm.host_primitive(text).unwrap(), Some(first));
            vm.collect(true);
            assert!(vm.native_cell(first).is_none());
            let next = vm.host_primitive(text).unwrap().unwrap();
            let Some(NativeCell::String(s)) = vm.native_cell(next) else {
                panic!("Missing image string");
            };
            assert_eq!(s.to_string_lossy(), "coast");
        });
    }

    #[test]
    fn recycled_slots_start_white_in_both_mark_sets() {
        let mut gc = Collector {
            marking: true,
            marked: vec![true; 3],
            dirty: vec![true; 3],
            ..Default::default()
        };
        gc.cycle.marks = vec![true; 3];
        gc.reset_slot(1);
        assert_eq!(gc.marked, [true, false, true]);
        assert_eq!(gc.dirty, gc.marked);
        assert_eq!(gc.cycle.marks, gc.marked);
        assert!(gc.was_marked(atoms::ATOMS));
        assert_eq!(
            idx(BASE + MAX_IMAGE_CELLS as V - 1),
            Some(MAX_IMAGE_CELLS - 1)
        );
        assert_eq!(idx(atoms::ATOMS), None);
    }

    #[test]
    fn minor_sweeps_both_reused_and_appended_slots() {
        let mut vm = test_vm();
        vm.array(vec![]);
        vm.array(vec![]);
        let tail = vm.array(vec![]);
        vm.scoped_roots(&[tail], |vm| vm.collect(true));
        let old_len = vm.heap.len();
        let reused = vm.array(vec![]);
        let dead_reused = vm.array(vec![]);
        for _ in 0..vm.free.len() {
            vm.array(vec![]);
        }
        let appended = vm.array(vec![]);
        let dead_appended = vm.array(vec![]);
        assert!(idx(dead_reused).unwrap() < old_len);
        assert_eq!(idx(appended), Some(old_len));
        vm.scoped_roots(&[reused, appended], |vm| vm.collect(false));
        assert!(vm.gc.was_marked(reused));
        assert!(vm.gc.was_marked(appended));
        assert!(vm.cell(dead_reused).is_none());
        assert!(vm.cell(dead_appended).is_none());
        #[cfg(feature = "gc-profile")]
        if vm.gc.experiment.delay {
            assert_eq!(vm.gc.promoted, 0);
            vm.scoped_roots(&[reused, appended], |vm| vm.collect(false));
        }
        assert_eq!(vm.gc.promoted, 2);
    }

    #[test]
    fn idle_cleanup_trims_a_sparse_heap_after_the_last_batch() {
        let mut vm = test_vm();
        for _ in 0..8192 {
            vm.alloc_image_cell(NativeCell::string("temporary"))
                .unwrap();
        }
        let peak = vm.heap.len();
        vm.begin_mark();
        while vm.gc.marking {
            vm.mark_slice(false);
        }
        assert!(vm.cleaning());
        while vm.cleaning() {
            vm.cleanup_slice(Instant::now());
        }
        assert!(vm.heap.len() + 8192 <= peak);
        assert!(vm.free.iter().all(|&i| i < vm.heap.len()));
        vm.collect(true);
    }

    #[test]
    fn full_sweeps_release_large_scratch_buffers_and_reuse_holes() {
        let mut vm = test_vm();
        for _ in 0..8192 {
            vm.array(vec![]);
        }
        let tail = vm.array(vec![]);
        let len = vm.heap.len();
        assert!(vm.gc.reused.is_empty());
        vm.scoped_roots(&[tail], |vm| {
            vm.collect(true);
            assert!(vm.free.len() >= 8192);
            assert!(vm.gc.retired.capacity() < 8192);
            for _ in 0..8192 {
                vm.array(vec![]);
            }
            assert_eq!(vm.heap.len(), len);
            assert!(vm.gc.reused.capacity() >= 8192);
            vm.collect(true);
            assert!(vm.gc.reused.capacity() < 8192);
            assert!(vm.gc.retired.capacity() < 8192);
            assert!(vm.gc.was_marked(tail));
        });
    }
}
