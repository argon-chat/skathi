use super::{boolean, num, Cell, Vm, U, V};

impl Vm {
    pub(super) fn map_call(&mut self, name: &str, receiver: V, args: &[V]) -> V {
        self.map_method(name, receiver, args, false)
    }

    pub(super) fn map_method(&mut self, name: &str, receiver: V, args: &[V], managed: bool) -> V {
        let Some(Cell::Map(entries)) = self.cell(receiver) else {
            return self.fail("Map call requires a Map receiver");
        };
        let key = match args.first().copied().unwrap_or(U) {
            k if k == num(-0.) => num(0.),
            k => k,
        };
        let other = args.get(1).copied().unwrap_or(U);
        match name {
            "get" | "has" | "delete" | "set" => {
                let at = entries.iter().position(|&(k, _)| {
                    self.equal(k, key) || (!self.equal(k, k) && !self.equal(key, key))
                });
                match name {
                    "get" => at.map_or(U, |i| entries[i].1),
                    "has" => boolean(at.is_some()),
                    "delete" => {
                        if let Some(i) = at
                            && let Some(Cell::Map(entries)) = self.cell_mut(receiver)
                        {
                            entries.remove(i);
                        }
                        boolean(at.is_some())
                    }
                    _ => {
                        if at.is_none() && entries.len() >= 1_000_000 {
                            return self.fail("Map exceeds the entry limit");
                        }
                        self.mutate_cell(receiver, |cell| {
                            let Cell::Map(entries) = cell else {
                                unreachable!()
                            };
                            if let Some(i) = at {
                                entries[i].1 = other
                            } else {
                                entries.push((key, other))
                            }
                        });
                        receiver
                    }
                }
            }
            "clear" => {
                if let Some(Cell::Map(entries)) = self.cell_mut(receiver) {
                    entries.clear()
                }
                U
            }
            "keys" | "values" => {
                let result = entries
                    .iter()
                    .map(|&(k, v)| if name == "keys" { k } else { v })
                    .collect();
                self.array(result)
            }
            "entries" => {
                let pairs = entries
                    .clone()
                    .into_iter()
                    .map(|(k, v)| self.array(vec![k, v]))
                    .collect();
                self.array(pairs)
            }
            "forEach" => {
                if !self.callable(key) {
                    return self.fail("Map.forEach needs a callback");
                }
                let mut index = 0;
                loop {
                    let Some(Cell::Map(entries)) = self.cell(receiver) else {
                        return self.fail("Map was released while iterating");
                    };
                    let Some(&(k, v)) = entries.get(index) else {
                        break;
                    };
                    self.scoped_roots(&[key, other, v, k, receiver], |m| {
                        m.dispatch_inner(key, other, &[v, k, receiver], U, managed)
                    });
                    if self.failed() {
                        return U;
                    }
                    let Some(Cell::Map(entries)) = self.cell(receiver) else {
                        return self.fail("Map was released while iterating");
                    };
                    if entries.get(index).map(|p| p.0) != Some(k) {
                        return self
                            .fail("Deletion of visited entries during Map.forEach is unsupported");
                    }
                    index += 1;
                }
                U
            }
            _ => self.fail(format!("Unsupported Map method {name}")),
        }
    }
}
