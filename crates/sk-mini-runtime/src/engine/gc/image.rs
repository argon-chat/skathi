use super::{Collector, Vm, BASE, V};
use std::mem::offset_of;

struct Entry {
    slots: usize,
    reused: usize,
    host_depth: u32,
    root_end: Option<usize>,
}

#[derive(Default)]
pub(super) struct Images {
    pub(super) pending: bool,
    pub(super) released: bool,
    pub(super) roots: Vec<V>,
    entries: Vec<Entry>,
    published: bool,
}

impl Vm {
    pub(crate) const IMAGE_POLL: usize =
        offset_of!(Vm, gc) + offset_of!(Collector, images) + offset_of!(Images, pending);

    pub(crate) fn enter_image_scope(&mut self) {
        let gc = &mut self.gc;
        gc.images.entries.push(Entry {
            slots: self.heap.len(),
            reused: gc.reused.len(),
            host_depth: self.depth,
            root_end: None,
        });
        gc.images.pending |= gc.every_guard;
    }

    pub(crate) fn leave_image_scope(&mut self) {
        let images = &mut self.gc.images;
        if images.entries.pop().unwrap().root_end.is_none() {
            return;
        }
        // protect_callers publishes every ancestor before its children.
        let end = images.entries.last().map_or(0, |e| e.root_end.unwrap());
        images.roots.truncate(end);
        images.released = true;
        images.pending = true;
    }

    // Rust callers can keep raw handles in arbitrary containers. Freeze the occupied
    // slots at each re-entry, materializing the snapshots only if a sweep is due.
    fn protect_callers(&mut self) {
        let images = &mut self.gc.images;
        if images.entries.last().unwrap().root_end.is_some() {
            return;
        }
        let mut held = vec![false; self.heap.len()];
        for &v in &images.roots {
            held[(v - BASE) as usize] = true;
        }
        for entry in &mut images.entries {
            if entry.root_end.is_some() {
                continue;
            }
            // A hole at entry may now hold a temporary from this very call.
            let holes = &self.gc.reused[entry.reused..];
            for &i in holes {
                held[i] = true;
            }
            for (i, cell) in self.heap[..entry.slots].iter().enumerate() {
                if !held[i] && cell.is_some() {
                    images.roots.push(BASE + i as V);
                    held[i] = true;
                }
            }
            for &i in holes {
                held[i] = false;
            }
            entry.root_end = Some(images.roots.len());
        }
    }

    pub(super) fn checked_gc_depth(&self) -> usize {
        let images = &self.gc.images;
        if let Some(active) = images.entries.last() {
            assert!(
                images.published && images.entries.iter().all(|e| e.root_end.is_some()),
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
    }

    pub(crate) fn collect_image(&mut self, roots: &[V], words: usize) {
        assert!(self.image_poll_due());
        self.protect_callers();
        self.gc.scanned += roots.len();
        self.gc.possible += words;
        self.gc.images.published = true;
        // Generated code can store directly between operations. Trace the entire
        // reachable graph while all image frames are stopped.
        self.scoped_roots(roots, |vm| vm.collect(true));
        self.gc.images.published = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Image;

    #[test]
    fn unpublished_scopes_preserve_the_outer_snapshot() {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let host = vm.array(vec![]);
        vm.enter_image_scope();
        vm.protect_callers();
        vm.enter_image_scope();
        vm.enter_image_scope();
        vm.leave_image_scope();
        vm.leave_image_scope();

        vm.protect_callers();
        let mut roots = Vec::new();
        vm.roots(&mut roots);
        assert!(roots.contains(&host));
        vm.leave_image_scope();
        vm.end_turn_gc();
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
        vm.protect_callers();
        assert!(vm.gc.images.roots.contains(&host));
        assert!(vm.gc.images.roots.contains(&outer));
        assert!(!vm.gc.images.roots.contains(&inner));
        vm.leave_image_scope();
        assert!(!vm.gc.images.roots.contains(&outer));
        assert!(vm.gc.images.roots.contains(&host));
        vm.leave_image_scope();
        assert!(vm.gc.images.roots.is_empty());
        vm.end_turn_gc();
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
