use super::*;

#[derive(Default)]
pub(super) struct Shape {
    generation: Option<u64>,
    names: Vec<String>,
    offsets: Vec<u32>,
}
impl Shape {
    pub fn reset(&mut self) {
        self.generation = None;
        self.names.clear()
    }
    fn prepare(&mut self, g: G, obj: u64, st: &sql::Statement, proto: u64, generation: u64) -> u64 {
        let n = st.column_count();
        // SAFETY: the witness is rooted on the statement. Offsets are used only with its original structure.
        unsafe {
            if self.generation.replace(generation) == Some(generation)
                || n as usize == self.names.len()
                    && (0..n).all(|i| self.names[i as usize] == st.column_name(i))
            {
                return slot_get(g, obj, "rowShape");
            }
            self.names = (0..n).map(|i| st.column_name(i)).collect();
            let witness = self.witness(g, proto);
            slot_set(g, obj, "rowShape", witness);
            witness
        }
    }
    fn witness(&mut self, g: G, proto: u64) -> u64 {
        let n = self.names.len();
        // SAFETY: the witness and offsets describe these exact keys in the active context.
        unsafe {
            if n > 0 && n <= 64 {
                self.offsets.resize(n, 0);
                let keys: Vec<_> = self.names.iter().map(|name| atom(g, name)).collect();
                let result = glue::rjs_row_shape(
                    g,
                    proto,
                    keys.as_ptr(),
                    n as u32,
                    self.offsets.as_mut_ptr(),
                );
                for key in keys {
                    glue::rjs_atom_free(g, key)
                }
                if result == 0 {
                    UNDEF
                } else {
                    result
                }
            } else {
                UNDEF
            }
        }
    }
}
pub(super) fn row(
    g: G,
    obj: u64,
    state: &statement::StmtState,
    st: &sql::Statement,
    array: bool,
) -> Js<u64> {
    let n = st.column_count();
    // SAFETY: obj is the live statement and roots its prototype and witness.
    unsafe {
        let proto = slot_get(g, obj, "rowProto");
        let witness = if array {
            UNDEF
        } else {
            state
                .shape
                .borrow_mut()
                .prepare(g, obj, st, proto, state.generation.get())
        };
        state.shape.borrow().make(
            g,
            proto,
            witness,
            (0..n).map(|i| st.column(i)),
            state.safe.get(),
            array,
        )
    }
}

impl Shape {
    fn make(
        &self,
        g: G,
        proto: u64,
        witness: u64,
        columns: impl ExactSizeIterator<Item = Value>,
        safe: bool,
        array: bool,
    ) -> Js<u64> {
        // SAFETY: shaped values stay on JSC's conservatively scanned stack. In the
        // fallback each new cell is installed on the row before allocating the next.
        unsafe {
            if witness != UNDEF {
                let mut values = [UNDEF; 64];
                let n = columns.len();
                for (i, column) in columns.enumerate() {
                    values[i] = bind::js(g, column, safe)?
                }
                return Ok(glue::rjs_row_make(
                    g,
                    witness,
                    self.offsets.as_ptr(),
                    values.as_ptr(),
                    n as u32,
                ));
            }
            let row = if array {
                new_array(g)
            } else {
                new_object(g, proto)
            };
            for (i, column) in columns.enumerate() {
                let v = bind::js(g, column, safe)?;
                if array {
                    glue::rjs_define_index(g, row, i as u32, v);
                } else {
                    glue::rjs_define_v(g, row, js_string(g, &self.names[i]), v);
                }
            }
            Ok(row)
        }
    }
}
pub(super) fn batch(
    g: G,
    names: Vec<String>,
    values: Vec<Value>,
    safe: bool,
    array: bool,
) -> Js<u64> {
    let n = names.len();
    let mut shape = Shape {
        names,
        ..Default::default()
    };
    // SAFETY: the stack holds the witness and output array through the last row.
    unsafe {
        let out = new_array(g);
        if let Some(count) = values.len().checked_div(n) {
            let witness = if array {
                UNDEF
            } else {
                shape.witness(g, UNDEF)
            };
            let mut columns = values.into_iter();
            for index in 0..count {
                let row = shape.make(g, UNDEF, witness, columns.by_ref().take(n), safe, array)?;
                glue::rjs_define_index(g, out, index as u32, row);
            }
        }
        Ok(out)
    }
}
