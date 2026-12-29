mod atoms;
mod gc;
use gc::Collector;

pub type V = u64;
const TAG: u64 = 0x7ff9000000000000;
pub const U: V = TAG;
const BASE: V = TAG + 16;
fn idx(v: V) -> Option<usize> {
    let i = v.wrapping_sub(BASE);
    (i < atoms::ATOMS - BASE).then_some(i as usize)
}

enum Cell {
    Str(String),
    List(Vec<V>),
    Map(Vec<(V, V)>),
}

#[derive(Default)]
pub struct Vm {
    gc: Collector,
    heap: Vec<Option<Cell>>,
    free: Vec<usize>,
    err: Option<String>,
}

impl Vm {
    pub(crate) fn fail(&mut self, why: impl Into<String>) -> V {
        if self.err.is_none() {
            self.err = Some(why.into());
        }
        U
    }
    fn cell(&self, v: V) -> Option<&Cell> {
        self.heap.get(idx(v)?)?.as_ref()
    }
    fn mutate_cell<R>(&mut self, v: V, edit: impl FnOnce(&mut Cell) -> R) -> Option<R> {
        let i = idx(v)?;
        let cell = self.heap.get_mut(i)?.as_mut()?;
        self.gc.remember(i);
        let before = Collector::bytes(cell);
        let result = edit(cell);
        self.gc
            .charge(Collector::bytes(cell).saturating_sub(before));
        Some(result)
    }
    pub(crate) fn string(&mut self, s: String) -> V {
        self.alloc(Cell::Str(s))
    }
    pub(crate) fn array(&mut self, xs: Vec<V>) -> V {
        self.alloc(Cell::List(xs))
    }
}
