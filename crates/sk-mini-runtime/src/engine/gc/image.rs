use super::{Collector, Vm, BASE, V};
use std::mem::offset_of;
use std::time::Instant;

const MAX_DEBT: usize = 1024 * 1024;

struct Entry {
    slots: usize,
    reused: usize,
    host_depth: u32,
    start: Option<usize>,
    cursor: usize,
    published: bool,
    callback_loop: bool,
    defer_until: usize,
}

#[derive(Default)]
pub(super) struct Images {
    pub(super) pending: bool,
    defer_allocation_poll: usize,
    pub(super) released: bool,
    pub(super) host_pass: bool,
    pub(super) interrupted: bool,
    pub(super) roots: Vec<V>,
    positions: Vec<u32>,
    entries: Vec<Entry>,
    published: bool,
}

impl Collector {
    pub(super) fn image_allocation_due(&self) -> bool {
        self.allocated >= self.threshold && self.allocated >= self.images.defer_allocation_poll
    }
}

impl Images {
    pub(super) fn trim(&mut self, slots: usize) {
        if self.entries.is_empty() {
            self.positions.truncate(slots);
            if self.positions.capacity() > 2 * slots + 2048 {
                self.positions.shrink_to(slots + 1024);
                self.roots.shrink_to(slots + 1024);
            }
        }
    }
}

impl Vm {
    pub(crate) const IMAGE_POLL: usize =
        offset_of!(Vm, gc) + offset_of!(Collector, images) + offset_of!(Images, pending);

    pub(crate) fn enter_image_scope(&mut self) {
        let gc = &mut self.gc;
        // A short call can hand its garbage to a young collection at the host boundary.
        // Inside the image a poll pins the caller snapshot and starts a full traversal.
        if gc.images.entries.is_empty() && gc.majors != 0 && !gc.stress && !gc.slice_stress {
            gc.images.defer_allocation_poll = gc.allocated.min(gc.threshold) + MAX_DEBT / 2;
        }
        // The enclosing native loop publishes its accumulated results between callbacks.
        // Prefer that boundary over freezing all previous temporaries on each short call.
        let defer_until = if gc.images.entries.last().is_some_and(|e| e.callback_loop) {
            gc.allocated.saturating_add(128 * 1024)
        } else {
            0
        };
        gc.images.entries.push(Entry {
            slots: self.heap.len(),
            reused: gc.reused.len(),
            host_depth: self.depth,
            start: None,
            cursor: 0,
            published: false,
            callback_loop: false,
            defer_until,
        });
        gc.images.pending |= gc.every_guard;
    }

    pub(crate) fn enter_callback_loop(&mut self) {
        self.enter_image_scope();
        self.gc.images.entries.last_mut().unwrap().callback_loop = true;
    }

    pub(crate) fn leave_image_scope(&mut self) {
        let images = &mut self.gc.images;
        let entry = images.entries.pop().unwrap();
        if images.entries.is_empty() {
            images.defer_allocation_poll = 0;
        }
        let Some(start) = entry.start else {
            return;
        };
        images.roots.truncate(start);
        self.gc.cycle.image_roots = self.gc.cycle.image_roots.min(start);
        if images.entries.is_empty() {
            // A partial traversal may already have marked the entire caller snapshot.
            // Start the host pass with fresh marks once those handles are released.
            images.released = true;
            self.gc.cancel_mark();
        }
        self.gc.images.pending = true;
    }

    // Before the next sweep, occupied slots at entry are the last survivors,
    // appended cells and the prefix of reused holes that predates this call.
    fn protect_callers(&mut self, mut budget: usize) -> bool {
        let gc = &mut self.gc;
        let images = &mut gc.images;
        for entry in &mut images.entries {
            if entry.published {
                continue;
            }
            entry.start.get_or_insert(images.roots.len());
            let total = entry.slots + entry.reused;
            let end = entry.cursor.saturating_add(budget).min(total);
            for slot in entry.cursor..end {
                let i = if slot < entry.slots {
                    if gc.marked.get(slot) == Some(&false) {
                        continue;
                    }
                    slot
                } else {
                    gc.reused[slot - entry.slots]
                };
                if i >= images.positions.len() {
                    images.positions.resize(i + 1, 0);
                }
                let v = BASE + i as V;
                // Truncating a snapshot invalidates positions without visiting every slot.
                if images.roots.get(images.positions[i] as usize) != Some(&v) {
                    images.positions[i] = images.roots.len() as u32;
                    images.roots.push(v);
                }
            }
            budget -= end - entry.cursor;
            entry.cursor = end;
            if end < total {
                return false;
            }
            entry.published = true;
        }
        true
    }

    pub(super) fn checked_gc_depth(&self) -> usize {
        let images = &self.gc.images;
        if let Some(active) = images.entries.last() {
            assert!(
                images.published && images.entries.iter().all(|e| e.published),
                "Unpublished AOT roots"
            );
            assert_eq!(self.depth, active.host_depth);
            assert!(!self.native_cells.active.is_null());
        } else {
            assert_eq!(self.depth as usize, self.gc.frames.len());
        }
        self.depth as usize + images.entries.len()
    }

    pub(crate) fn image_poll_due(&self) -> bool {
        self.gc.images.pending
            && !self.native_cells.active.is_null()
            && !self.gc.finalizing
            && !self.gc.in_gc
            && self.gc.frames.iter().all(|f| f.managed)
            && (!self.gc.images.host_pass
                || self.gc_requested()
                || self.gc.every_guard
                || self.gc.allocated.saturating_sub(self.gc.threshold) >= MAX_DEBT)
            && (self.gc.every_guard
                || self.gc_requested()
                || self
                    .gc
                    .images
                    .entries
                    .last()
                    .is_none_or(|e| e.published || self.gc.allocated >= e.defer_until))
    }

    pub(crate) fn collect_image(&mut self, roots: &[V], words: usize, start: Instant) {
        assert!(self.image_poll_due());
        self.gc.images.defer_allocation_poll = 0;
        let atomic =
            self.gc.every_guard || self.gc.atomic || self.gc.full_only || self.full_requested();
        let pressure = self.gc.allocated.saturating_sub(self.gc.threshold) >= MAX_DEBT;
        if !self.protect_callers(if atomic || pressure { usize::MAX } else { 4096 }) {
            let elapsed = start.elapsed();
            self.gc.root_time += elapsed;
            self.pause(elapsed, true);
            return;
        }
        if self.gc.images.host_pass {
            self.gc.images.interrupted = true;
            self.gc.images.host_pass = false;
        }
        self.gc.scanned += roots.len();
        self.gc.possible += words;
        self.gc.images.published = true;
        self.scoped_roots(roots, |vm| {
            if atomic {
                vm.collect_at(true, start);
            } else {
                if !vm.gc.marking {
                    vm.start_mark();
                }
                vm.mark_slice_at(pressure, start);
            }
        });
        self.gc.images.published = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Image;

    #[test]
    fn short_image_calls_leave_young_garbage_for_the_host() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        vm.gc.verify = true;
        vm.collect(true);
        vm.gc.charge(vm.gc.threshold - 1);
        vm.enter_image_scope();
        let garbage = vm.array(vec![]);
        vm.enter_image_scope();
        vm.gc.charge(128 * 1024);
        vm.leave_image_scope();
        assert!(!vm.gc.images.pending);
        vm.leave_image_scope();
        vm.end_turn_gc();
        assert!(vm.cell(garbage).is_none());
        assert_eq!((vm.gc.majors, vm.gc.minors), (1, 1));
    }

    #[test]
    fn repeated_image_entries_cannot_defer_polls_indefinitely() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        vm.collect(true);
        vm.gc.charge(vm.gc.threshold - 1);
        for _ in 0..4 {
            vm.enter_image_scope();
            vm.gc.charge(MAX_DEBT / 8);
            vm.leave_image_scope();
        }
        assert!(!vm.gc.images.pending);
        vm.enter_image_scope();
        vm.gc.charge(1);
        assert!(vm.gc.images.pending);
        vm.leave_image_scope();
    }

    #[test]
    fn partial_snapshots_resume_without_promoting_later_allocations() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        for _ in 0..256 {
            vm.array(vec![]);
        }
        let tail = vm.array(vec![]);
        vm.scoped_roots(&[tail], |vm| vm.collect(true));
        let first = vm.array(vec![]);
        vm.enter_image_scope();
        assert!(!vm.protect_callers(4));
        let second = vm.array(vec![]);
        vm.enter_image_scope();
        assert!(!vm.protect_callers(4));
        vm.leave_image_scope();
        let third = vm.array(vec![]);
        while !vm.protect_callers(16) {}
        let roots = &vm.gc.images.roots;
        assert!(roots.contains(&tail) && roots.contains(&first));
        assert!(!roots.contains(&second) && !roots.contains(&third));
        vm.leave_image_scope();
        assert!(vm.gc.images.roots.is_empty());
    }

    #[test]
    fn returning_mid_scan_releases_the_snapshot_on_idle_ticks() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        vm.gc.slice_stress = true;
        vm.gc.verify = true;
        vm.simulated = true;
        vm.collect(true);
        let host = vm.array(vec![]);
        vm.enter_image_scope();
        assert!(vm.protect_callers(usize::MAX));
        vm.start_mark();
        let i = (host - BASE) as usize;
        vm.gc.cycle.marks.resize(vm.heap.len(), false);
        vm.gc.cycle.marks[i] = true;
        vm.leave_image_scope();
        assert!(vm.active());
        for _ in 0..4096 {
            if !vm.gc_in_progress() {
                break;
            }
            vm.tick(vm.now);
        }
        assert!(!vm.gc_in_progress());
        assert!(vm.cell(host).is_none());
    }

    #[test]
    fn unpublished_scopes_preserve_the_outer_snapshot() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let host = vm.array(vec![]);
        vm.enter_image_scope();
        assert!(vm.protect_callers(usize::MAX));
        vm.enter_image_scope();
        vm.enter_image_scope();
        vm.leave_image_scope();
        vm.leave_image_scope();

        assert!(vm.protect_callers(usize::MAX));
        let mut roots = Vec::new();
        vm.roots(&mut roots);
        assert!(roots.contains(&host));
        vm.leave_image_scope();
        vm.end_turn_gc();
        while vm.gc.marking {
            vm.mark_slice(false);
        }
        assert!(vm.cell(host).is_none());
    }

    #[test]
    fn nested_snapshots_distinguish_reused_slots_and_release_only_their_own_roots() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let holes = [vm.array(vec![]), vm.array(vec![])];
        let host = vm.array(vec![]);
        vm.scoped_roots(&[host], |vm| vm.collect(true));
        vm.enter_image_scope();
        let outer = vm.array(vec![]);
        vm.enter_image_scope();
        let inner = vm.array(vec![]);
        assert!(holes.contains(&outer) && holes.contains(&inner));
        assert!(vm.protect_callers(usize::MAX));
        assert!(vm.gc.images.roots.contains(&host));
        assert!(vm.gc.images.roots.contains(&outer));
        assert!(!vm.gc.images.roots.contains(&inner));
        vm.leave_image_scope();
        assert!(!vm.gc.images.roots.contains(&outer));
        assert!(vm.gc.images.roots.contains(&host));
        vm.leave_image_scope();
        assert!(vm.gc.images.roots.is_empty());
        vm.end_turn_gc();
        while vm.gc.marking {
            vm.mark_slice(false);
        }
        assert!(vm.cell(host).is_none());
    }

    #[test]
    #[should_panic(expected = "Unpublished AOT roots")]
    fn collection_rejects_an_image_outside_a_safepoint() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        vm.enter_image_scope();
        vm.collect(true);
    }
}
