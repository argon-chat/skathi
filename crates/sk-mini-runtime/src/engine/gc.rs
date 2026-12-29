use super::*;
mod incremental;
use std::collections::HashSet;
use std::time::{Duration, Instant};

#[derive(Default)]
struct MarkCycle {
    marks: Vec<bool>,
    work: Vec<V>,
    cursor: Option<(usize, usize)>,
    elapsed: Duration,
    start_allocated: usize,
    slices: usize,
}

#[derive(Default)]
pub(super) struct Collector {
    pub in_gc: bool,
    pub pumping: bool,
    pub(super) finalizing: bool,
    retired: Vec<usize>,
    pub roots: Vec<V>,
    pub kept: HashSet<V>,
    pub allocated: usize,
    pub threshold: usize,
    pub promoted: usize,
    pub promoted_bytes: usize,
    pub mark_slices: usize,
    pub incremental: usize,
    pub rescans: usize,
    pub marking: bool,
    cycle: MarkCycle,
    poll_in: usize,
    slice_stress: bool,
    pub total: Duration,
    pub longest: Duration,
    pub reclaimed: usize,
    pub peak_slots: usize,
    pub minors: usize,
    pub majors: usize,
    pub minor_time: Duration,
    pub full_time: Duration,
    pub old_scans: usize,
    verify: bool,
    last_full_live: usize,
    since_full: usize,
    todo: Vec<V>,
    marked: Vec<bool>,
    young: Vec<usize>,
    dirty: Vec<bool>,
    remembered: Vec<usize>,
    samples: Vec<u32>,
}

impl Collector {
    pub(super) fn was_marked(&self, v: V) -> bool {
        (atoms::ATOMS..atoms::END).contains(&v)
            || idx(v).is_some_and(|i| self.marked.get(i) == Some(&true))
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
    }

    pub(super) fn bytes(cell: &Cell) -> usize {
        let extra = match cell {
            Cell::Str(s) => s.capacity(),
            Cell::List(xs) => xs.capacity() * size_of::<V>(),
            Cell::Map(xs) => xs.capacity() * size_of::<(V, V)>(),
        };
        size_of::<Option<Cell>>() + extra
    }

    // Between collections, a set mark bit means the slot belongs to the old generation.
    pub(super) fn remember(&mut self, i: usize) {
        // A modified black object must be scanned again, including a partially read array.
        if self.marking && self.cycle.marks.get(i) == Some(&true) {
            self.cycle.marks[i] = false;
            self.cycle.work.push(BASE + i as V);
            if self.cycle.cursor.is_some_and(|(owner, _)| owner == i) {
                self.cycle.cursor = None;
            }
            self.rescans += 1;
        }
        if self.marked.get(i) == Some(&true) && !self.dirty[i] {
            self.dirty[i] = true;
            self.remembered.push(i);
        }
    }
}

impl Vm {
    pub(crate) fn scoped_roots<R>(&mut self, roots: &[V], run: impl FnOnce(&mut Self) -> R) -> R {
        let base = self.gc.roots.len();
        self.gc.roots.extend(roots);
        let result = run(self);
        self.gc.roots.truncate(base);
        result
    }

    pub(super) fn alloc(&mut self, cell: Cell) -> V {
        self.gc.charge(Collector::bytes(&cell));
        let index = if let Some(i) = self.free.pop() {
            self.gc.reset_slot(i);
            self.heap[i] = Some(cell);
            i
        } else {
            if self.heap.len() >= 1_000_000 {
                return self.fail("Object budget exceeded");
            }
            self.heap.push(Some(cell));
            self.gc.peak_slots = self.gc.peak_slots.max(self.heap.len());
            self.heap.len() - 1
        };
        self.gc.young.push(index);
        BASE + index as V
    }

    fn roots(&mut self, todo: &mut Vec<V>) {
        todo.extend(&self.gc.roots);
        todo.extend(&self.gc.kept);
    }

    fn children(&self, i: usize, todo: &mut Vec<V>) {
        let Some(cell) = &self.heap[i] else { return };
        match cell {
            Cell::List(xs) => todo.extend(xs),
            Cell::Map(map) => {
                for &(k, v) in map {
                    todo.extend([k, v]);
                }
            }
            Cell::Str(_) => {}
        }
    }

    fn occupied(&self, i: usize) -> bool {
        let valid = self.heap.get(i).is_some_and(Option::is_some);
        assert!(valid || !self.gc.verify, "Dangling handle {i}");
        valid
    }

    fn mark(&self, marked: &mut [bool], todo: &mut Vec<V>) {
        while let Some(v) = todo.pop() {
            let Some(i) = idx(v) else { continue };
            if !self.occupied(i) || marked[i] {
                continue;
            }
            marked[i] = true;
            self.children(i, todo);
        }
    }

    fn check_safe(&mut self) {
        assert!(!self.gc.in_gc && !self.gc.finalizing);
    }

    pub(crate) fn collect(&mut self, full: bool) {
        let start = Instant::now();
        self.check_safe();
        self.gc.marking = false;
        self.gc.cycle.work.clear();
        self.gc.cycle.cursor = None;
        let mut marked = std::mem::take(&mut self.gc.marked);
        marked.resize(self.heap.len(), false);
        let mut todo = std::mem::take(&mut self.gc.todo);
        self.roots(&mut todo);
        if full {
            marked.fill(false);
        } else {
            self.gc.old_scans += self.gc.remembered.len();
            for &i in &self.gc.remembered {
                self.children(i, &mut todo);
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
        self.mark(&mut marked, &mut todo);
        if todo.capacity() < 65536 {
            self.gc.todo = todo;
        }
        self.sweep(marked, full);
        self.pause(start.elapsed(), full);
    }

    fn sweep(&mut self, marked: Vec<bool>, full: bool) {
        let before = self.heap.len() - self.free.len();
        self.gc.in_gc = true;
        if full {
            for (i, c) in self.heap.iter().enumerate() {
                if !marked[i] && c.is_some() {
                    self.gc.retired.push(i);
                }
            }
        } else {
            // Every survivor is promoted. No old-to-young edges remain after this sweep.
            for &i in &self.gc.young {
                if marked[i] {
                    self.gc.promoted += 1;
                    let cell = self.heap[i].as_ref().unwrap();
                    self.gc.promoted_bytes += Collector::bytes(cell);
                } else {
                    self.gc.retired.push(i);
                }
            }
        }
        for &i in &self.gc.retired {
            self.heap[i] = None;
        }
        let after = before - self.gc.retired.len();
        self.gc.reclaimed += before - after;
        self.gc.allocated = 0;
        self.gc.young.clear();
        for i in self.gc.remembered.drain(..) {
            self.gc.dirty[i] = false;
        }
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
        self.free.append(&mut self.gc.retired);
        if full && self.heap.len() > 2 * after + 2048 {
            while self.heap.last().is_some_and(Option::is_none) {
                self.heap.pop();
            }
            self.free.retain(|i| *i < self.heap.len());
            if self.heap.capacity() > self.heap.len() * 3 {
                self.heap.shrink_to(self.heap.len() + 1024);
            }
            self.gc.marked.truncate(self.heap.len());
            self.gc.dirty.truncate(self.heap.len());
        }
    }

    fn pause(&mut self, elapsed: Duration, full: bool) {
        self.gc.total += elapsed;
        if full {
            self.gc.full_time += elapsed;
        } else {
            self.gc.minor_time += elapsed;
        }
        self.gc.longest = self.gc.longest.max(elapsed);
        if self.gc.samples.capacity() != 0 {
            let us = elapsed.as_micros() as u32;
            if self.gc.samples.len() < 4096 {
                self.gc.samples.push(us);
            } else {
                let i = (self.gc.minors + self.gc.majors - self.gc.incremental
                    + self.gc.mark_slices
                    - 1)
                    % 4096;
                self.gc.samples[i] = us;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_vm() -> Vm {
        let mut vm = Vm::default();
        vm.gc.verify = true;
        vm.gc.slice_stress = true;
        vm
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
        assert_eq!(idx(atoms::ATOMS), None);
    }
}
