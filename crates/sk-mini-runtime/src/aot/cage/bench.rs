use super::*;
use crate::bench::{distribution, process_memory};
use serde_json::{json, Value};
use std::time::Instant;

const COUNT: usize = 1 << 18;
const BATCH: usize = 256;
const MIXED: [usize; 8] = [24, 40, 48, 80, 264, 520, 72, 32];

fn trim_suffix(blocks: &[Block]) {
    ARENA.with(|arena| {
        // Account for every owner before discarding any pages.
        assert_eq!(Rc::strong_count(arena), blocks.len() + 1);
        let mut next = PREFIX;
        for block in blocks {
            assert!(Rc::ptr_eq(&block.arena, arena));
            next = next.max(block.offset as usize + block.capacity());
        }
        let mut state = arena.state.borrow_mut();
        let top = next.next_multiple_of(CHUNK);
        if top < state.committed {
            let start = arena.reservation.as_ptr().wrapping_add(top);
            let len = state.committed - top;
            #[cfg(windows)]
            // SAFETY: this whole-chunk suffix of our reservation contains no live blocks.
            let ok = unsafe { VirtualFree(start, len, 0x4000) != 0 };
            #[cfg(unix)]
            // SAFETY: the empty suffix is page-aligned and stays reserved for the arena.
            let ok = unsafe {
                libc::madvise(start.cast(), len, libc::MADV_DONTNEED) == 0
                    && libc::mprotect(start.cast(), len, libc::PROT_NONE) == 0
            };
            assert!(ok);
        }
        for offsets in &mut state.free {
            offsets.retain(|&offset| (offset as usize) < next);
        }
        state.next = next;
        state.committed = top;
    });
}

fn memory(blocks: &[Block], sizes: [usize; 8]) -> Value {
    let (retained, free) = usage();
    assert!(blocks.len().is_multiple_of(sizes.len()));
    let groups = blocks.len() / sizes.len();
    let requested = groups * sizes.iter().sum::<usize>();
    assert_eq!(
        retained,
        groups * sizes.map(block_size).iter().sum::<usize>()
    );
    ARENA.with(|arena| {
        let state = arena.state.borrow();
        let committed = state.committed - PREFIX;
        assert_eq!(committed, retained + free);
        let mut occupied = vec![false; committed / CHUNK];
        for block in blocks {
            let start = block.offset as usize - PREFIX;
            let end = start + block.capacity();
            occupied[start / CHUNK..end.div_ceil(CHUNK)].fill(true);
        }
        let empty = occupied.iter().filter(|&&b| !b).count();
        let suffix = occupied.iter().rev().take_while(|&&b| !b).count();
        let entries = state.free.iter().map(Vec::capacity).sum::<usize>();
        json!({
            "process": process_memory(),
            "reserved_bytes": RESERVE - PREFIX,
            "committed_bytes": committed,
            "requested_bytes": requested,
            "retained_bytes": retained,
            "class_slack_bytes": retained - requested,
            "free_bytes": free,
            "unused_tail_bytes": state.committed - state.next,
            "empty_interior_bytes": (empty - suffix) * CHUNK,
            "empty_suffix_bytes": suffix * CHUNK,
            "free_list_capacity_bytes": entries * size_of::<u32>(),
        })
    })
}

fn burst(blocks: &mut Vec<Block>, sizes: [usize; 8]) -> Value {
    let held = blocks.len();
    let mut batches = Vec::with_capacity(COUNT / BATCH);
    let mut grow = Vec::with_capacity(COUNT / BATCH);
    let mut warm = Vec::with_capacity(COUNT / BATCH);
    let timer = Instant::now();
    ARENA.with(|arena| {
        let mut committed = arena.state.borrow().committed;
        for _ in (held..COUNT).step_by(BATCH) {
            let start = Instant::now();
            for i in 0..BATCH {
                blocks.push(Block::zeroed(sizes[i % sizes.len()]));
            }
            let ns = start.elapsed().as_nanos() as u64;
            batches.push(ns);
            let top = arena.state.borrow().committed;
            if top > committed {
                grow.push(ns);
                committed = top;
            } else {
                warm.push(ns);
            }
        }
    });
    let elapsed = timer.elapsed();
    assert_eq!(blocks.len(), COUNT);
    for (i, block) in blocks.iter().enumerate() {
        // SAFETY: every requested size includes one initialized, aligned u32.
        unsafe {
            let mark = block.ptr().cast::<u32>();
            assert_eq!(mark.read(), if i < held { block.offset } else { 0 });
            mark.write(block.offset);
        }
    }
    json!({
        "allocations": COUNT - held,
        "allocations_per_sec": (COUNT - held) as f64 / elapsed.as_secs_f64(),
        "batch_ns": distribution(&batches),
        "growth_batch_ns": distribution(&grow),
        "steady_batch_ns": distribution(&warm),
        "memory": memory(blocks, sizes),
    })
}

fn release(blocks: &mut Vec<Block>, all: bool, trim: bool) -> Value {
    let start = Instant::now();
    if all {
        blocks.clear();
    } else {
        // A live island near the midpoint pins the interior free chunks.
        blocks.truncate(COUNT / 2 + BATCH);
        blocks.drain(COUNT / 64..COUNT / 2);
    }
    let drop_ns = start.elapsed().as_nanos();
    let trim_ns = if trim {
        let start = Instant::now();
        trim_suffix(blocks);
        start.elapsed().as_nanos()
    } else {
        0
    };
    json!({
        "drop_ns": drop_ns,
        "trim_ns": trim_ns,
        "memory": memory(blocks, MIXED),
    })
}

#[test]
#[ignore = "manual arena growth and reuse measurements"]
fn arena_chunks() {
    let policy = std::env::var("SK_MINI_CAGE").unwrap_or_else(|_| "cache".into());
    assert!(matches!(policy.as_str(), "cache" | "trim"));
    let trim = policy == "trim";
    let mut blocks = Vec::with_capacity(COUNT);
    assert_eq!(usage(), (0, 0));
    let before = memory(&blocks, MIXED);
    let cold = burst(&mut blocks, MIXED);
    let peak = usage();
    let sparse = release(&mut blocks, false, trim);
    let committed = usage().0 + usage().1;
    assert_eq!(committed < peak.0 + peak.1, trim);
    let refill = burst(&mut blocks, MIXED);
    assert_eq!(usage(), peak);
    let empty = release(&mut blocks, true, trim);
    assert_eq!(usage(), (0, if trim { 0 } else { committed }));
    let new_class = burst(&mut blocks, [192; 8]);
    println!(
        "\n{}",
        json!({
            "bench": "arena_chunks", "policy": policy, "batch": BATCH,
            "prefix_bytes": PREFIX, "chunk_bytes": CHUNK,
            "before": before, "cold": cold, "sparse": sparse, "refill": refill,
            "empty": empty, "new_class": new_class,
        })
    );
}
