use super::super::objects;
use super::{calls, read, ty, Calls, Header, NativeCell, RuntimeTable};
use crate::aot::word;
#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::{_mm_prefetch, _MM_HINT_T0};

const REQUESTS: usize = 58;
const MAX_SLOTS: usize = 64;
const MAX_DEPTH: usize = 6;
const CACHE_LINE: usize = 64;

// The compiler encodes one tag byte in each PrefetchStep.
const ROW: u8 = 0;
const ELEMENT: u8 = 1;
const FIELDS: u8 = 2;
const FIELD: u8 = 3;
const FIRST_ELEMENT: u8 = 4;
const SECOND_ELEMENT: u8 = 5;
const STORAGE: u8 = 6;

#[derive(Clone, Copy)]
enum Path {
    Root,
    Field(u8, u32),
    Element(u8, usize),
}

fn child(c: &Calls<'_>, value: u64, index: usize) -> Option<u64> {
    read(c, value).ok()?.values().get(index).copied()
}

fn follow(c: &Calls<'_>, paths: &[Path], path: Path, root: u64, depth: usize) -> Option<u64> {
    if depth > MAX_DEPTH {
        return None;
    }
    let parent = |slot: u8| follow(c, paths, *paths.get(slot as usize)?, root, depth + 1);
    match path {
        Path::Root => Some(root),
        Path::Element(slot, index) => child(c, parent(slot)?, index),
        Path::Field(slot, key) => {
            let base = parent(slot)?;
            if matches!(c.vm.native_cell(base), Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::COMPILED_OBJECT)
            {
                objects::own(c, base, key).ok().flatten()
            } else {
                None
            }
        }
    }
}

fn lines(start: *const u8, size: usize, count: u8) {
    for offset in (0..size.min(usize::from(count) * CACHE_LINE)).step_by(CACHE_LINE) {
        // SAFETY: the cell or its backing storage remains live, and the hint stays in bounds.
        unsafe {
            #[cfg(target_arch = "x86_64")]
            _mm_prefetch::<_MM_HINT_T0>(start.add(offset).cast());
            #[cfg(target_arch = "aarch64")]
            core::arch::asm!("prfm pldl1keep, [{addr}]", addr = in(reg) start.add(offset), options(nostack, readonly, preserves_flags));
        }
    }
}

fn visit(
    c: &Calls<'_>,
    array: u64,
    position: usize,
    steps: &[u8],
    mut hint: impl FnMut(*const u8, usize, u8),
) {
    // Reconstruct each row from its source to avoid retaining cell addresses across a GC.
    let mut paths = [Path::Root; MAX_SLOTS];
    let mut root = None;
    let mut field_parent = 0;
    for step in steps.chunks_exact(8) {
        let [kind, parent, slot, count] = step[4..8].try_into().unwrap();
        let path = match kind {
            ROW => {
                root = child(c, array, position.saturating_add(count as usize));
                continue;
            }
            ELEMENT => {
                root = child(c, array, position.saturating_add(slot as usize));
                Path::Root
            }
            FIELDS => {
                field_parent = parent;
                continue;
            }
            FIELD => Path::Field(field_parent, word(step, 0)),
            FIRST_ELEMENT | SECOND_ELEMENT => {
                Path::Element(parent, usize::from(kind == SECOND_ELEMENT))
            }
            STORAGE => {
                if let Some(&path) = paths.get(parent as usize)
                    && let Some(base) = root.and_then(|v| follow(c, &paths, path, v, 0))
                    && let Ok(array) = read(c, base)
                {
                    let storage = array.storage();
                    hint(storage.as_ptr().cast(), size_of_val(storage), count);
                }
                continue;
            }
            _ => return,
        };
        if kind != ELEMENT
            && let Some(out) = paths.get_mut(slot as usize)
        {
            *out = path;
        }
        let Some(cell) = root
            .and_then(|v| follow(c, &paths, path, v, 0))
            .and_then(|v| c.vm.native_cell(v))
        else {
            continue;
        };
        let size = match cell {
            NativeCell::Object(o) => size_of_val(&o[..]),
            _ => size_of::<Header>(),
        };
        hint(cell.address() as *const u8, size, count);
    }
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn prefetch(
    array: u64,
    position: usize,
    request: u32,
    instance: *const *const RuntimeTable,
) -> u64 {
    // SAFETY: the image supplies a live instance and a byte offset into its request table.
    let c = unsafe { calls(instance) };
    if let Ok(data) = c.image.records(REQUESTS, 4)
        && let Some(data) = data.get(request as usize..).filter(|data| data.len() >= 4)
        && let Some(steps) = data.get(4..4 + word(data, 0) as usize * 8)
    {
        visit(c, array, position, steps, lines);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::{callbacks, tests::fixture};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn prefetch_resolves_rows_and_nested_storage_without_invoking_js() {
        fixture("() {return 1}", |m, _| {
            let first = m.array(&[]).unwrap();
            let second = m.array(&[]).unwrap();
            let pair = m.array(&[first, second.clone()]).unwrap();
            let rows = m
                .array(&[pair.clone(), pair.clone(), pair.clone()])
                .unwrap();
            let steps = [
                [ELEMENT, 0, 2, 1],
                [ROW, 0, 0, 1],
                [SECOND_ELEMENT, 0, 1, 1],
                [STORAGE, 1, 0, 2],
            ]
            .into_iter()
            .flat_map(|tag| [0; 4].into_iter().chain(tag))
            .collect::<Vec<_>>();
            // SAFETY: the entire graph stays rooted in this pinned instance.
            unsafe { m.context() };
            callbacks::with_frame(&mut m.vm, |c| {
                let mut seen = Vec::new();
                visit(c, rows.bits, 0, &steps, |ptr, n, count| {
                    seen.push(ptr as u64);
                    lines(ptr, n, count);
                });
                assert_eq!(
                    seen,
                    [
                        pair.bits,
                        second.bits,
                        read(c, second.bits)?.storage().as_ptr() as u64
                    ]
                );
                visit(c, rows.bits, usize::MAX, &steps, |_, _, _| {
                    panic!("out of bounds")
                });
                Ok(())
            })
            .unwrap();
        });
    }
}
