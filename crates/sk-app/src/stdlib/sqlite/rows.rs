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
            let witness = if n > 0 && n <= 64 {
                self.offsets.resize(n as usize, 0);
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
            };
            slot_set(g, obj, "rowShape", witness);
            witness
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
    let safe = state.safe.get();
    // SAFETY: values for a shaped row stay on JSC's conservatively scanned stack. In the
    // fallback each new cell is installed on the row before allocating the next.
    unsafe {
        let proto = slot_get(g, obj, "rowProto");
        if !array {
            let witness =
                state
                    .shape
                    .borrow_mut()
                    .prepare(g, obj, st, proto, state.generation.get());
            if witness != UNDEF {
                let mut values = [UNDEF; 64];
                for i in 0..n {
                    values[i as usize] = bind::js(g, st.column(i), safe)?
                }
                return Ok(glue::rjs_row_make(
                    g,
                    witness,
                    state.shape.borrow().offsets.as_ptr(),
                    values.as_ptr(),
                    n as u32,
                ));
            }
        }
        let row = if array {
            new_array(g)
        } else {
            new_object(g, proto)
        };
        for i in 0..n {
            let v = bind::js(g, st.column(i), safe)?;
            if array {
                glue::rjs_define_index(g, row, i as u32, v);
            } else {
                glue::rjs_define_v(
                    g,
                    row,
                    js_string(g, &state.shape.borrow().names[i as usize]),
                    v,
                );
            }
        }
        Ok(row)
    }
}
