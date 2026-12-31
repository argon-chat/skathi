use super::*;
use serde::Serialize;
use std::collections::BTreeMap;
use std::panic::Location;

#[derive(Default)]
pub(super) struct Experiment {
    pub(super) range_scans: usize,
    pub(super) range_edges: usize,
    pub(super) delay: bool,
    pub(super) survivors: Vec<usize>,
    carried: Vec<usize>,
    pub(super) profile: Option<Box<Profile>>,
}

impl Experiment {
    pub(super) fn new() -> Self {
        Self {
            delay: std::env::var("SK_GC_TENURE").as_deref() == Ok("2"),
            profile: std::env::var_os("SK_GC_PROFILE").map(|_| Box::default()),
            ..Self::default()
        }
    }

    pub(super) fn carry_writes(&mut self, writes: &mut Vec<usize>, marked: &[bool]) {
        self.carried.clear();
        if !self.survivors.is_empty() {
            // An edge installed this turn can still point into the nursery next turn,
            // including one from a survivor that was just promoted.
            writes.retain(|&i| marked[i]);
            std::mem::swap(writes, &mut self.carried);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Site {
    Image(u32),
    Native(&'static Location<'static>),
}

impl Site {
    fn name(self) -> String {
        match self {
            Self::Image(id) => format!("aot:{id}"),
            Self::Native(loc) => {
                let path = loc.file().replace('\\', "/");
                let path = path.rsplit("/src/").next().unwrap();
                format!("{path}:{}:{}", loc.line(), loc.column())
            }
        }
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Cohort {
    observed: usize,
    observed_bytes: usize,
    reachable: usize,
    reachable_bytes: usize,
    retained: usize,
    retained_bytes: usize,
    backing_bytes: usize,
    reachable_backing_bytes: usize,
    retained_backing_bytes: usize,
}

#[derive(Default, Serialize)]
struct Space {
    last: usize,
    peak: usize,
    sum: usize,
}

impl Space {
    fn sample(&mut self, bytes: usize) {
        self.last = bytes;
        self.peak = self.peak.max(bytes);
        self.sum += bytes;
    }
}

#[derive(Default)]
pub(super) struct Profile {
    slots: Vec<Option<(Site, usize)>>,
    cohorts: BTreeMap<(Site, usize), Cohort>,
    young: Space,
    old: Space,
    backing: Space,
    garbage: Space,
    managed: Space,
    sweeps: usize,
}

impl Profile {
    pub(super) fn allocate(&mut self, i: usize, site: &'static Location<'static>) {
        if i >= self.slots.len() {
            self.slots.resize(i + 1, None);
        }
        self.slots[i] = Some((Site::Native(site), 0));
    }
}

impl Vm {
    pub(crate) fn record_allocation_site(&mut self, address: u64, site: u32) {
        if let Some(profile) = &mut self.gc.experiment.profile {
            let i = self.native_cells.handle(address).and_then(idx).unwrap();
            profile.slots[i] = Some((Site::Image(site), 0));
        }
    }

    pub(super) fn scan_survivors(&mut self, marked: &mut [bool], todo: &mut Vec<V>) {
        // Keep the previous live bitmap intact for image snapshots until the minor starts.
        for &i in &self.gc.experiment.survivors {
            marked[i] = false;
        }
        for &i in &self.gc.experiment.carried {
            if !self.gc.dirty[i] {
                self.gc.old_scans += 1;
                self.children(i, todo);
            }
        }
    }

    pub(super) fn finish_survivors(&mut self, marked: &[bool], full: bool) {
        if full {
            self.gc.experiment.survivors.clear();
            return;
        }
        for i in self.gc.experiment.survivors.drain(..) {
            if marked[i] {
                self.gc.promoted += 1;
                self.gc.promoted_bytes += Collector::bytes(self.heap[i].as_ref().unwrap())
                    + self.bridge.buffers.owner_bytes(BASE + i as V);
            } else {
                self.gc.retired.push(i);
            }
        }
    }

    pub(super) fn sample_survival(&mut self, marked: &[bool], full: bool) {
        let Some(mut profile) = self.gc.experiment.profile.take() else {
            return;
        };
        // A minor also retains unreachable old cells. Measure reachability independently.
        let mut live = vec![false; self.heap.len()];
        let mut work = Vec::new();
        self.roots(&mut work);
        self.mark(&mut live, &mut work);
        let (mut young, mut old, mut backing, mut garbage) = (0, 0, 0, 0);
        for (i, cell) in self.heap.iter().enumerate() {
            let Some(cell) = cell else { continue };
            let (site, age) = profile.slots[i].unwrap();
            let bucket = if age < 4 {
                age
            } else {
                1 << age.min(32).ilog2()
            };
            let row = profile.cohorts.entry((site, bucket)).or_default();
            let store = self.bridge.buffers.owner_bytes(BASE + i as V);
            let bytes = Collector::bytes(cell) + store;
            row.observed += 1;
            row.observed_bytes += bytes;
            row.backing_bytes += store;
            if live[i] {
                assert!(marked[i], "Lost live cell {i}");
                row.reachable += 1;
                row.reachable_bytes += bytes;
                row.reachable_backing_bytes += store;
            }
            if marked[i] {
                row.retained += 1;
                row.retained_bytes += bytes;
                row.retained_backing_bytes += store;
                backing += store;
                if !live[i] {
                    garbage += bytes;
                }
                if !full && self.gc.experiment.delay && age == 0 {
                    young += bytes;
                } else {
                    old += bytes;
                }
                profile.slots[i] = Some((site, age + 1));
            } else {
                profile.slots[i] = None;
            }
        }
        profile.young.sample(young);
        profile.old.sample(old);
        profile.managed.sample(young + old);
        profile.backing.sample(backing);
        profile.garbage.sample(garbage);
        profile.sweeps += 1;
        self.gc.experiment.profile = Some(profile);
    }

    pub(in crate::engine) fn survival_stats(&self, stats: &mut Json) {
        stats["tenure"] = (1 + usize::from(self.gc.experiment.delay)).into();
        stats["arrayRangeScans"] = self.gc.experiment.range_scans.into();
        stats["arrayRangeEdges"] = self.gc.experiment.range_edges.into();
        let Some(p) = &self.gc.experiment.profile else {
            return;
        };
        let mut sites = serde_json::json!({});
        for (&(site, age), row) in &p.cohorts {
            sites[site.name()][age.to_string()] = serde_json::json!(row);
        }
        stats["survival"] = serde_json::json!({
            "sites": sites, "sweeps": p.sweeps, "youngBytes": p.young,
            "oldBytes": p.old, "managedBytes": p.managed, "backingBytes": p.backing,
            "unreachableBytes": p.garbage, "sealedBytes": self.atoms.storage_bytes()
        });
    }

    pub(crate) fn static_leaf_bytes(&self, address: u64) -> usize {
        match self.native_cell(address) {
            Some(cell @ (NativeCell::String(_) | NativeCell::BigInt(_))) => {
                size_of::<Option<Cell>>() + cell.bytes()
            }
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vm() -> Vm {
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        vm.gc.verify = true;
        vm.gc.experiment.delay = true;
        vm.collect(true);
        vm
    }

    #[test]
    fn promoted_parents_keep_the_next_cohort_for_one_more_minor() {
        let mut vm = vm();
        let owner = vm.array(vec![]);
        vm.scoped_roots(&[owner], |vm| {
            vm.collect(false);
            let child = vm.array(vec![owner]);
            vm.mutate_items(owner, |xs| xs.push(child));
            vm.collect(false);
            assert_eq!(vm.gc.promoted, 1);
            vm.collect(false);
            assert_eq!(vm.gc.promoted, 2);
            assert!(vm.cell(child).is_some());
            assert!(vm.gc.experiment.carried.is_empty());
        });
        vm.collect_incremental();
        assert!(vm.cell(owner).is_none());
    }

    #[test]
    fn dead_dirty_survivors_do_not_root_their_children_or_recycled_slots() {
        let mut vm = vm();
        let owner = vm.array(vec![]);
        vm.scoped_roots(&[owner], |vm| vm.collect(false));
        let child = vm.array(vec![owner]);
        vm.mutate_items(owner, |xs| xs.push(child));
        let survivor = vm.array(vec![]);
        vm.scoped_roots(&[survivor], |vm| vm.collect(false));
        assert!(vm.cell(owner).is_none() && vm.cell(child).is_none());
        assert!(vm.gc.experiment.carried.is_empty());
        let reuse = vm.array(vec![]);
        assert!([owner, child].contains(&reuse));
        vm.collect(false);
        assert!(vm.cell(reuse).is_none() && vm.cell(survivor).is_none());
    }

    #[test]
    fn profiles_distinguish_reachable_and_retained_storage_across_slot_reuse() {
        let mut vm = vm();
        let mut profile = Profile::default();
        profile
            .slots
            .resize(vm.heap.len(), Some((Site::Native(Location::caller()), 1)));
        vm.gc.experiment.profile = Some(Box::new(profile));
        let owner = vm.aot_array_buffer(4096, None).unwrap();
        let slot = idx(owner).unwrap();
        let site = vm.gc.experiment.profile.as_ref().unwrap().slots[slot]
            .unwrap()
            .0;
        let a = vm.aot_typed_new(2, &[owner]).unwrap();
        let b = vm.aot_typed_new(2, &[owner]).unwrap();
        vm.scoped_roots(&[a, b], |vm| {
            vm.collect(false);
            let profile = vm.gc.experiment.profile.as_ref().unwrap();
            assert_eq!(profile.backing.last, 4096);
            assert!(profile.young.last > 4096);
            vm.collect(false);
            let profile = vm.gc.experiment.profile.as_ref().unwrap();
            assert_eq!(profile.young.last, 0);
            assert_eq!(profile.backing.last, 4096);
        });
        vm.collect(false);
        let profile = vm.gc.experiment.profile.as_ref().unwrap();
        assert!(profile.garbage.last >= 4096);
        let row = &profile.cohorts[&(site, 2)];
        assert_eq!(
            (row.reachable_backing_bytes, row.retained_backing_bytes),
            (0, 4096)
        );
        vm.collect(true);
        let profile = vm.gc.experiment.profile.as_ref().unwrap();
        assert_eq!(profile.backing.last, 0);
        assert_eq!(profile.garbage.last, 0);
        let next = vm.array(vec![]);
        let slot = idx(next).unwrap();
        let profile = vm.gc.experiment.profile.as_ref().unwrap();
        let (_, age) = profile.slots[slot].unwrap();
        assert_eq!(age, 0);
    }
}
