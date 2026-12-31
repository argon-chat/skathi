use super::{idx, Cell, BASE, V};
use crate::bench::{distribution, process_memory};
use serde_json::{json, Value};
use std::{hint::black_box, time::Instant};

type Slot = Option<Cell>;
type Page = Option<Box<[Slot]>>;
const PAGE: usize = 1024;
const PEAK: usize = 768 * PAGE;
const LIVE: usize = PEAK / 8;
const BATCH: usize = 256;

trait Store: Default {
    const NAME: &'static str;
    fn put(&mut self, i: usize, cell: Cell, growth: &mut Vec<u64>);
    fn read(&self, i: usize) -> Option<&Cell>;
    fn clear_slot(&mut self, i: usize);
    fn trim(&mut self, len: usize) -> usize;
    fn layout(&self, len: usize) -> (usize, usize, usize);
}

impl Store for Vec<Slot> {
    const NAME: &'static str = "vec";

    fn put(&mut self, i: usize, cell: Cell, growth: &mut Vec<u64>) {
        if i < self.len() {
            self[i] = Some(cell);
        } else if i == self.capacity() {
            let start = Instant::now();
            self.push(Some(cell));
            growth.push(start.elapsed().as_nanos() as u64);
        } else {
            self.push(Some(cell));
        }
    }

    fn read(&self, i: usize) -> Option<&Cell> {
        self.get(i)?.as_ref()
    }

    fn clear_slot(&mut self, i: usize) {
        self[i] = None;
    }

    fn trim(&mut self, _: usize) -> usize {
        while self.last().is_some_and(Option::is_none) {
            self.pop();
        }
        if self.capacity() > self.len() * 3 {
            self.shrink_to(self.len() + 1024);
        }
        self.len()
    }

    fn layout(&self, len: usize) -> (usize, usize, usize) {
        (self.capacity(), self.capacity() - len, 0)
    }
}

impl Store for Vec<Page> {
    const NAME: &'static str = "paged";

    fn put(&mut self, i: usize, cell: Cell, growth: &mut Vec<u64>) {
        let p = i / PAGE;
        if let Some(Some(page)) = self.get_mut(p) {
            page[i % PAGE] = Some(cell);
        } else {
            let start = Instant::now();
            if p == self.len() {
                self.push(None);
            }
            self[p] = Some(std::iter::repeat_with(|| None).take(PAGE).collect());
            self[p].as_mut().unwrap()[i % PAGE] = Some(cell);
            growth.push(start.elapsed().as_nanos() as u64);
        }
    }

    fn read(&self, i: usize) -> Option<&Cell> {
        self.get(i / PAGE)?.as_ref()?[i % PAGE].as_ref()
    }

    fn clear_slot(&mut self, i: usize) {
        self[i / PAGE].as_mut().unwrap()[i % PAGE] = None;
    }

    fn trim(&mut self, mut len: usize) -> usize {
        while len != 0 && self.read(len - 1).is_none() {
            len -= 1;
        }
        self.truncate(len.div_ceil(PAGE));
        for page in self {
            if page
                .as_ref()
                .is_some_and(|cells| cells.iter().all(Option::is_none))
            {
                *page = None;
            }
        }
        len
    }

    fn layout(&self, len: usize) -> (usize, usize, usize) {
        let capacity = self.iter().flatten().count() * PAGE;
        (
            capacity,
            len.next_multiple_of(PAGE) - len,
            self.capacity() * size_of::<Page>(),
        )
    }
}

#[derive(Default)]
struct Heap<S> {
    slots: S,
    free: Vec<usize>,
    len: usize,
}

impl<S: Store> Heap<S> {
    fn value(&self, handle: V) -> Option<(V, V)> {
        match self.slots.read(idx(handle)?)? {
            Cell::Proxy(key, version) => Some((*key, *version)),
            _ => unreachable!(),
        }
    }

    fn fill(&mut self, version: V) -> Value {
        let count = PEAK - self.len + self.free.len();
        let mut growth = Vec::with_capacity(PEAK / PAGE);
        let mut batches = Vec::with_capacity(count / BATCH);
        let timer = Instant::now();
        for _ in 0..count / BATCH {
            let start = Instant::now();
            for _ in 0..BATCH {
                let i = self.free.pop().unwrap_or_else(|| {
                    self.len += 1;
                    self.len - 1
                });
                self.slots
                    .put(i, Cell::Proxy(BASE + i as V, version), &mut growth);
            }
            batches.push(start.elapsed().as_nanos() as u64);
        }
        let elapsed = timer.elapsed();
        assert_eq!(self.len, PEAK);
        assert!(self.free.is_empty());
        json!({
            "allocations": count, "batch_size": BATCH,
            "allocations_per_sec": count as f64 / elapsed.as_secs_f64(),
            "batch_ns": distribution(&batches), "growth_ns": distribution(&growth)
        })
    }

    fn release(&mut self, keep: impl Fn(usize) -> bool) -> Value {
        let start = Instant::now();
        for i in 0..self.len {
            if !keep(i) {
                self.slots.clear_slot(i);
                self.free.push(i);
            }
        }
        let clear_ns = start.elapsed().as_nanos() as u64;
        let start = Instant::now();
        // Mirror trim_heap after a full collection. Each fixture drops seven eighths.
        self.len = self.slots.trim(self.len);
        self.free.retain(|&i| i < self.len);
        let reserve = self.free.len() + 1024;
        if self.free.capacity() > 2 * reserve {
            self.free.shrink_to(reserve);
        }
        let trim_ns = start.elapsed().as_nanos() as u64;
        assert_eq!(self.len - self.free.len(), LIVE);
        json!({"clear_ns": clear_ns, "trim_ns": trim_ns})
    }

    fn report(&self, phase: &str, mutation: Value) {
        let (capacity, tail, directory) = self.slots.layout(self.len);
        let live = self.len - self.free.len();
        let bytes = size_of::<Slot>();
        let free_list = self.free.capacity() * size_of::<usize>();
        let mut checksum = 0;
        let mut occupied = 0;
        for i in 0..self.len {
            let handle = BASE + i as V;
            if let Some((key, _)) = self.value(handle) {
                assert_eq!(key, handle);
                checksum += i as V + 1;
                occupied += 1;
            }
        }
        assert_eq!(occupied, live);
        let scan = |stride: usize| {
            let start = Instant::now();
            let mut sum = 0;
            for i in 0..self.len {
                let j = if stride == 1 {
                    i
                } else {
                    i * stride % self.len
                };
                if let Some((key, _)) = self.value(BASE + j as V) {
                    sum += key - BASE + 1;
                }
            }
            let sum = black_box(sum);
            let ns = start.elapsed().as_nanos() as u64;
            assert_eq!(sum, checksum);
            ns
        };
        // The stride is coprime to both lengths, so each pass visits every handle once.
        let sequential = scan(1);
        let strided = scan(17089);
        println!(
            "\n{}",
            json!({
                "bench": "slots", "policy": S::NAME, "phase": phase, "mutation": mutation,
                "slot_bytes": bytes, "page_slots": PAGE, "len": self.len, "live": live,
                "live_bytes": live * bytes, "slot_capacity_bytes": capacity * bytes,
                "released_page_bytes": (self.len + tail - capacity) * bytes,
                "capacity": capacity, "tail_bytes": tail * bytes,
                "fragmentation_bytes": (capacity - tail - live) * bytes,
                "free_bytes": (capacity - live) * bytes, "free_list_bytes": free_list,
                "directory_bytes": directory, "retained_bytes": capacity * bytes + free_list + directory,
                "sequential_ns": sequential, "strided_ns": strided, "checksum": checksum,
                "process": process_memory()
            })
        );
    }
}

fn run<S: Store>() {
    let mut heap = Heap::<S>::default();
    println!(
        "\n{}",
        json!({"bench": "slots", "policy": S::NAME, "phase": "start", "process": process_memory()})
    );
    let first = heap.fill(1);
    heap.report("peak", first);
    let anchor = BASE + (LIVE - 1) as V;
    let mut step = |phase: &str, change: fn(&mut Heap<S>) -> Value| {
        let before = heap.value(anchor).unwrap();
        let mutation = change(&mut heap);
        assert_eq!(heap.value(anchor), Some(before));
        heap.report(phase, mutation);
    };
    step("scattered", |h| h.release(|i| i % 8 == 7));
    step("refill_scattered", |h| h.fill(2));
    step("clustered", |h| h.release(|i| i / PAGE % 8 == 7));
    step("refill_clustered", |h| h.fill(3));
    step("tail", |h| h.release(|i| i < LIVE));
}

#[test]
#[ignore = "manual slot storage comparison"]
fn slots() {
    match std::env::var("SK_MINI_SLOT_STORE").as_deref() {
        Ok("vec") | Err(std::env::VarError::NotPresent) => run::<Vec<Slot>>(),
        Ok("paged") => run::<Vec<Page>>(),
        _ => panic!("Set SK_MINI_SLOT_STORE to vec or paged."),
    }
}
