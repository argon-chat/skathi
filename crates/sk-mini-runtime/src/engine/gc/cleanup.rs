use super::*;

impl Vm {
    pub(in crate::engine) fn cleaning(&self) -> bool {
        self.gc.cleanup.is_some()
    }

    pub(super) fn reclaim_batch(&mut self, drain: bool) {
        let start = Instant::now();
        let keep = if drain {
            0
        } else {
            self.gc.deferred.len().saturating_sub(512)
        };
        // Detached cells own their cage addresses until all side tables are clear.
        for cell in self.gc.deferred.drain(keep..) {
            self.native_cells.retire(cell.address());
        }
        self.gc.sweep_time += start.elapsed();
        if keep != 0 {
            self.gc.images.pending = true;
            return;
        }

        // A callback can allocate and register another weak handle. Keep every
        // retired slot quarantined through the last callback in this batch.
        let start = Instant::now();
        self.red_ctx();
        let mut cleanup = self.gc.cleanup.take().unwrap();
        self.gc.finalizing = true;
        let done = cleanup.run_batch(if drain { usize::MAX } else { 64 });
        self.gc.finalizing = false;
        self.gc.cleanup_time += start.elapsed();
        if done {
            if self.free.is_empty() {
                std::mem::swap(&mut self.free, &mut self.gc.retired);
            } else {
                self.free.append(&mut self.gc.retired);
            }
            // Only trim between image scopes. A suspended caller can still
            // refer to the pre-sweep slot count and reuse log.
            let live = self.heap.len() - self.free.len();
            if !drain && self.native_cells.active.is_null() && self.heap.len() > 2 * live + 2048 {
                let trim = Instant::now();
                self.trim_heap(live);
                self.gc.sweep_time += trim.elapsed();
            }
            self.gc.images.pending = self.gc.every_guard
                || (self.gc.images.released && self.native_cells.active.is_null())
                || self.gc.allocated >= self.gc.threshold
                || self.gc_requested();
        } else {
            self.gc.cleanup = Some(cleanup);
            self.gc.images.pending = true;
        }
    }

    pub(super) fn drain_cleanup(&mut self) {
        if self.cleaning() {
            self.reclaim_batch(true);
        }
    }

    fn cleanup_pause(&mut self, start: Instant) {
        let elapsed = start.elapsed();
        self.pause(elapsed, true);
        self.extend_gc_time(elapsed);
    }

    pub(in crate::engine) fn finish_cleanup(&mut self) {
        if self.cleaning() {
            let start = Instant::now();
            self.drain_cleanup();
            self.cleanup_pause(start);
        }
    }

    pub(in crate::engine) fn cleanup_slice(&mut self, start: Instant) {
        self.gc.cleanup_slices += 1;
        let pressure = self.gc.allocated >= self.gc.threshold || self.gc_requested();
        self.gc.forced += usize::from(pressure);
        self.reclaim_batch(pressure);
        self.cleanup_pause(start);
    }

    pub(crate) fn poll_image_cleanup(&mut self, start: Instant) -> bool {
        if !self.cleaning() {
            return false;
        }
        self.cleanup_slice(start);
        true
    }
}
