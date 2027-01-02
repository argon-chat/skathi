use super::*;
use crate::aot::cell::PROPERTY_BATCH;

impl Vm {
    pub(in crate::engine) fn begin_mark(&mut self) {
        if self.gc.marking {
            return;
        }
        self.finish_cleanup();
        self.gc.images.host_pass = self.gc.images.released;
        self.start_mark();
        self.mark_slice(false);
    }

    pub(super) fn start_mark(&mut self) {
        self.jobs.begin_scan();
        self.gc.cycle.image_roots = 0;
        self.gc.cycle.started = false;
        self.gc.marking = true;
        self.gc.cycle.slices = 0;
        self.gc.cycle.elapsed = Duration::ZERO;
        self.gc.cycle.start_allocated = self.gc.allocated;
    }

    fn scan_range(&self, cycle: &mut MarkCycle, i: usize, start: usize) {
        let next = start + 128;
        let more = match &self.heap[i] {
            Some(Cell::Aot(cell)) => {
                if start == 0 {
                    let pos = cycle.properties.take().unwrap_or_default();
                    cycle.properties = self.native_cells.trace_dynamic(
                        cell.address(),
                        &mut cycle.work,
                        pos,
                        PROPERTY_BATCH,
                    );
                    if cycle.properties.is_some() {
                        cycle.cursor = Some((i, 0));
                        return;
                    }
                    self.header(i, &mut cycle.work);
                }
                let edges = cell.references();
                // Inline array pops may shorten the visible prefix between slices.
                self.native_cells.trace(
                    &edges[start.min(edges.len())..edges.len().min(next)],
                    &mut cycle.work,
                );
                next < edges.len()
            }
            Some(Cell::List(xs)) => {
                if start == 0 {
                    self.header(i, &mut cycle.work);
                }
                cycle.work.extend(&xs[start..xs.len().min(next)]);
                next < xs.len()
            }
            Some(Cell::Promise(p)) => {
                if start == 0 {
                    self.header(i, &mut cycle.work);
                }
                p.trace_range(&mut cycle.work, start, next)
            }
            Some(Cell::Map(entries)) => {
                if start == 0 {
                    self.header(i, &mut cycle.work);
                }
                for &(k, v) in &entries[start..entries.len().min(next)] {
                    cycle.work.extend([k, v]);
                }
                next < entries.len()
            }
            _ => {
                self.children(i, &mut cycle.work);
                false
            }
        };
        if more {
            cycle.cursor = Some((i, next));
        }
    }

    pub(in crate::engine) fn mark_slice(&mut self, finish: bool) {
        if !self.gc.marking {
            return;
        }
        self.mark_slice_at(finish, Instant::now());
    }

    pub(super) fn mark_slice_at(&mut self, finish: bool, start: Instant) {
        self.check_safe();
        let other = self.gc.root_time + self.gc.remark_time;
        self.gc.root_time += start.elapsed();
        let mut cycle = std::mem::take(&mut self.gc.cycle);
        if cycle.slices == 0 {
            cycle.marks.clear();
        }
        cycle.marks.resize(self.heap.len(), false);
        cycle.slices += 1;
        self.gc.mark_slices += 1;
        let stress = self.gc.slice_stress;
        let drain = finish
            || self.heap.len() - self.free.len() >= 950_000
            || self.gc.allocated - cycle.start_allocated >= 4 * 1024 * 1024
            || (self.gc.pumping && self.gc.allocated >= 4 * 1024 * 1024)
            || cycle.slices >= if stress { 4096 } else { 128 };
        self.gc.forced += usize::from(drain);
        // A wall-clock cutoff changes which scheduled tasks observe a finalizer
        // when the same input is replayed under different CPU load.
        let mut budget: usize = if stress { 32 } else { 2048 };
        loop {
            if !drain && budget == 0 {
                let elapsed = start.elapsed();
                self.gc.mark_time +=
                    elapsed.saturating_sub(self.gc.root_time + self.gc.remark_time - other);
                cycle.elapsed += elapsed;
                self.gc.cycle = cycle;
                self.gc.poll_in = if stress { 0 } else { 48 };
                self.gc.images.pending = true;
                self.pause(elapsed, true);
                return;
            }
            if cycle.cursor.is_none() && cycle.work.is_empty() {
                let roots = Instant::now();
                let limit = if drain { usize::MAX } else { budget.min(512) };
                let slots = &self.gc.images.roots[cycle.image_roots..];
                let count = slots.len().min(limit);
                cycle.work.extend_from_slice(&slots[..count]);
                cycle.image_roots += count;
                let jobs = self.jobs.scan(&mut cycle.work, limit - count);
                if count + jobs > 0 {
                    self.gc.root_time += roots.elapsed();
                    budget = budget.saturating_sub(count + jobs);
                    continue;
                }
                // The stack, host pins and other transient roots can change between slices.
                self.transient_roots(&mut cycle.work);
                self.jobs.trace_hooks(&mut cycle.work);
                cycle
                    .work
                    .retain(|&v| idx(v).is_some_and(|i| self.occupied(i) && !cycle.marks[i]));
                if cycle.started {
                    self.gc.remark_time += roots.elapsed();
                } else {
                    self.gc.root_time += roots.elapsed();
                    cycle.started = true;
                }
                if cycle.work.is_empty() {
                    break;
                }
            }
            let pending = cycle.work.len();
            if let Some((i, offset)) = cycle.cursor.take() {
                self.scan_range(&mut cycle, i, offset);
            } else if let Some(i) = cycle.work.pop().and_then(idx) {
                if self.occupied(i) && !cycle.marks[i] {
                    cycle.marks[i] = true;
                    self.scan_range(&mut cycle, i, 0);
                }
            }
            if !drain {
                let edges = cycle.work.len().saturating_sub(pending);
                budget = budget.saturating_sub(if stress { 1 } else { 1 + edges / 8 });
            }
        }
        self.gc.mark_time += start
            .elapsed()
            .saturating_sub(self.gc.root_time + self.gc.remark_time - other);
        if self.gc.verify {
            if !self.gc.weak_collections.is_empty() {
                self.mark_weak_values(&mut cycle.marks, &mut cycle.work);
            }
            self.roots(&mut cycle.work);
            let mut reference = vec![false; self.heap.len()];
            self.mark(&mut reference, &mut cycle.work);
            assert_eq!(
                reference
                    .iter()
                    .zip(&cycle.marks)
                    .position(|(&live, &marked)| live && !marked),
                None,
                "Incremental mark missed a reachable value"
            );
        }
        self.gc.marking = false;
        self.gc.incremental += 1;
        let marks = std::mem::replace(&mut cycle.marks, std::mem::take(&mut self.gc.marked));
        let previous = cycle.elapsed;
        self.gc.cycle = cycle;
        self.sweep(marks, true, !drain);
        self.timing(start.elapsed(), true, previous);
    }
}
