use lightningcss::rules::layer::LayerName;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Layers {
    named: HashMap<(u16, String), u16>,
    children: Vec<Vec<u16>>,
    pub current: u16,
    pub names: Vec<String>,
}

impl Layers {
    pub fn register(&mut self, name: Option<&LayerName>, diagnostics: &mut Vec<String>) -> u16 {
        let mut parent = self.current;
        if let Some(name) = name {
            for part in &name.0 {
                let key = (parent, part.to_string());
                if let Some(id) = self.named.get(&key) {
                    parent = *id;
                    continue;
                }
                parent = self.insert(parent, &key.1, diagnostics);
                self.named.insert(key, parent);
            }
            parent
        } else {
            self.insert(
                parent,
                &format!("(anonymous {})", self.names.len() + 1),
                diagnostics,
            )
        }
    }

    fn insert(&mut self, parent: u16, name: &str, diagnostics: &mut Vec<String>) -> u16 {
        if parent == 65534 || self.names.len() >= 65533 {
            crate::mapper::once(
                diagnostics,
                "More than 65533 cascade layers share the last rank. Combine some layers.".into(),
            );
            return 65534;
        }
        let id = self.names.len() as u16 + 1;
        self.names.push(if parent == 0 {
            name.to_owned()
        } else {
            format!("{}.{name}", self.names[parent as usize - 1])
        });
        if self.children.is_empty() {
            self.children.push(Vec::new());
        }
        self.children.push(Vec::new());
        self.children[parent as usize].push(id);
        id
    }

    pub fn rank(&self, ua: bool) -> u16 {
        if ua {
            0
        } else if self.current == 0 {
            u16::MAX
        } else {
            self.current
        }
    }

    pub fn finish(&mut self) -> impl Fn(u16) -> u16 + use<> {
        let mut ranks = vec![0; self.children.len()];
        let mut names = Vec::new();
        for list in &mut self.children {
            list.reverse();
        }
        let mut stack = vec![0];
        while let Some(&node) = stack.last() {
            if let Some(child) = self.children[node].pop() {
                stack.push(child as usize);
            } else {
                stack.pop();
                if node != 0 {
                    names.push(std::mem::take(&mut self.names[node - 1]));
                    ranks[node] = names.len() as u16;
                }
            }
        }

        *self = Self {
            names,
            ..Default::default()
        };
        move |id| ranks.get(id as usize).copied().unwrap_or(id)
    }
}

use super::RuleEntry;

pub(super) fn rollback(rules: &[&RuleEntry]) -> Vec<(usize, RuleEntry)> {
    use lightningcss::{declaration::DeclarationBlock, stylesheet::ParserOptions};
    use std::fmt::Write;
    let mut changes = Vec::new();
    if !rules.iter().any(|r| {
        r.decls.as_ref().is_some_and(|ds| {
            ds.iter()
                .any(|(_, v, _)| v.eq_ignore_ascii_case("revert-layer"))
        })
    }) {
        return changes;
    }
    for (index, rule) in rules.iter().enumerate() {
        let Some(decls) = &rule.decls else { continue };
        let mut body = String::new();
        let mut changed = false;
        for (i, (name, value, important)) in decls.iter().enumerate() {
            let reset = rules.iter().enumerate().any(|(j, other)| {
                other.layer == rule.layer
                    && other.pseudo == rule.pseudo
                    && other.states == rule.states
                    && other.ancestor == rule.ancestor
                    && other.decls.as_ref().is_some_and(|ds| {
                        ds.iter().enumerate().any(|(k, (prop, v, priority))| {
                            (prop == name || (prop == "all" && !name.starts_with("--")))
                                && v.eq_ignore_ascii_case("revert-layer")
                                && (*priority, j, k) >= (*important, index, i)
                        })
                    })
            });
            if reset {
                changed = true;
            } else {
                let _ = write!(
                    body,
                    "{name}:{value}{};",
                    if *important { "!important" } else { "" }
                );
            }
        }
        if changed {
            if let Ok(block) = DeclarationBlock::parse_string(&body, ParserOptions::default()) {
                let mut filtered = (*rule).clone();
                filtered.set_declarations(&crate::mapper::convert_block(&block));
                changes.push((index, filtered));
            }
        }
    }
    changes
}
