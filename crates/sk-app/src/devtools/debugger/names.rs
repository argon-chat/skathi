//! What the variables of a minified script are called in its sources, by the `names` of its map.

use super::{code_of, is_packaged, map_of};
use crate::devtools::lines::{words, Code, Generated};
use crate::devtools::maps::Map;
use redjs::debugger::{self as engine, ScopeKind};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

/// A scope's part of a script and of its map.
pub(super) struct Names {
    code: Rc<Code>,
    map: Rc<Map>,
    parts: Vec<Range<Generated>>,
}

impl Names {
    /// None for a scope whose code has the names of its source.
    pub fn of(
        pause: &engine::Pause,
        frame: engine::FrameId,
        scope: &engine::Scope,
    ) -> Option<Self> {
        let (script, from) = match &scope.at {
            _ if scope.object.is_some() => return None,
            Some(at) => (at.script, (at.line, at.column)),
            // The engine gives no place for it: it is that of the frame's own script.
            None if scope.kind == ScopeKind::Module => {
                let page = pause.frames(frame.to_parts().1, 1).ok()?;
                (page.list.first()?.script?, (0, 0))
            }
            None => return None,
        };
        let script = pause.debugger().script(script)?;
        if !is_packaged(&script) {
            return None;
        }
        let map = map_of(&script).ok().filter(|map| !map.names.is_empty())?;
        let code = code_of(pause.debugger(), script.id)?;
        let parts = match scope.kind {
            // A function may have its own variable of the same short name.
            ScopeKind::Script | ScopeKind::Module => code.outermost(),
            _ => vec![from..code.end_of_function(from)],
        };
        Some(Self { code, map, parts })
    }

    /// By their names in the code, those of `variables` that have another one in the source. One
    /// that stands for two is left out: a scope inside may have its own of that name.
    pub fn written(&self, variables: &[engine::Variable]) -> HashMap<String, String> {
        let mut found: HashMap<String, Option<&str>> = HashMap::new();
        let known: HashSet<&str> = variables.iter().map(|v| &*v.name).collect();
        for (at, name) in self.parts.iter().flat_map(|part| self.map.names_in(part)) {
            let Some(word) = self.code.word(at).filter(|word| known.contains(&**word)) else {
                continue;
            };
            let one = found.entry(word).or_insert(Some(name));
            if *one != Some(name) {
                *one = None;
            }
        }
        let one = found.into_iter();
        one.filter_map(|(word, name)| Some((word, name?.to_owned())))
            .collect()
    }
}

/// `code` as a person writes it, with the names its variables have in the frame.
pub(super) fn in_frame(pause: &engine::Pause, frame: engine::FrameId, code: &str) -> String {
    let wanted: HashSet<String> = words(code).map(|word| word.text).collect();
    let mut known: HashMap<String, String> = HashMap::new();
    for scope in pause.scopes(frame).unwrap_or_default() {
        let Some(names) = Names::of(pause, frame, &scope) else {
            continue;
        };
        let Ok(page) = pause.variables(scope.id, u32::MAX) else {
            continue;
        };
        let mut written = names.written(&page.list);
        for variable in page.list {
            let name = written.remove(&variable.name);
            let name = name.unwrap_or_else(|| variable.name.clone());
            if wanted.contains(&name) {
                known.entry(name).or_insert(variable.name);
            }
        }
    }
    renamed(code, &known)
}

/// The variable of the scope that a person calls `name`.
pub(super) fn in_scope(
    pause: &engine::Pause,
    frame: engine::FrameId,
    scope: &engine::Scope,
    name: &str,
) -> Option<String> {
    let names = Names::of(pause, frame, scope)?;
    let page = pause.variables(scope.id, u32::MAX).ok()?;
    let mut all = names.written(&page.list).into_iter();
    all.find(|(_, written)| written == name)
        .map(|(word, _)| word)
}

fn renamed(code: &str, known: &HashMap<String, String>) -> String {
    let units: Vec<u16> = code.encode_utf16().collect();
    let mut out = Vec::with_capacity(units.len());
    let mut from = 0;
    for word in words(code).filter(|word| !word.property) {
        let Some(name) = known.get(&word.text).filter(|name| **name != word.text) else {
            continue;
        };
        out.extend(&units[from..word.at.start]);
        if word.shorthand {
            out.extend(format!("{}:", word.text).encode_utf16());
        }
        out.extend(name.encode_utf16());
        from = word.at.end;
    }
    out.extend(&units[from..]);
    String::from_utf16_lossy(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expression_takes_the_names_of_the_code_where_it_means_a_variable() {
        let known = [("total", "n"), ("order", "t")];
        let known = known.map(|(a, b)| (a.to_owned(), b.to_owned())).into();
        let renamed = |code| renamed(code, &known);
        assert_eq!(renamed("total + order.total"), "n + t.total");
        assert_eq!(renamed("f(total, ...order)"), "f(n, ...t)");
        assert_eq!(
            renamed("({ total, order: 1, a: order })"),
            "({ total:n, order: 1, a: t })"
        );
        assert_eq!(
            renamed("'total' + `${total} total`"),
            "'total' + `${n} total`"
        );
        assert_eq!(renamed("a ? total : order"), "a ? n : t");
        assert_eq!(renamed("subtotal"), "subtotal");
    }
}
