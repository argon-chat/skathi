use super::*;

impl Vm {
    pub(in crate::engine) fn begin_mark(&mut self) {
        if self.gc.marking {
            return;
        }
        self.gc.marking = true;
        self.gc.cycle.slices = 0;
        self.gc.cycle.elapsed = Duration::ZERO;
        self.gc.cycle.start_allocated = self.gc.allocated;
        self.mark_slice(false);
    }

    fn scan_range(&self, cycle: &mut MarkCycle, i: usize, start: usize) {
        let next = start + 128;
        let more = match &self.heap[i] {
            Some(Cell::Aot(cell)) => {
                if start == 0 {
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
        let start = Instant::now();
        self.check_safe();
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
        // A wall-clock cutoff changes which scheduled tasks observe a finalizer
        // when the same input is replayed under different CPU load.
        let mut budget: usize = if stress { 32 } else { 2048 };
        loop {
            if cycle.cursor.is_none() && cycle.work.is_empty() {
                // Roots can change between slices without passing through a heap write barrier.
                self.roots(&mut cycle.work);
                cycle
                    .work
                    .retain(|&v| idx(v).is_some_and(|i| self.occupied(i) && !cycle.marks[i]));
                if cycle.work.is_empty() {
                    break;
                }
            }
            if !drain && budget == 0 {
                let elapsed = start.elapsed();
                cycle.elapsed += elapsed;
                self.gc.cycle = cycle;
                self.gc.poll_in = if stress { 0 } else { 48 };
                self.pause(elapsed, true);
                return;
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
        if !self.gc.weak_collections.is_empty() {
            self.mark_weak_values(&mut cycle.marks, &mut cycle.work);
        }
        if self.gc.verify {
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
        self.sweep(marks, true);
        self.timing(start.elapsed(), true, previous);
    }
}
