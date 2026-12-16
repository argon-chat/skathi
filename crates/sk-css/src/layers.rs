use crate::{media::Cond, Env};
use lightningcss::rules::layer::LayerName;
use std::{
    cell::{Ref, RefCell},
    collections::HashMap,
    rc::Rc,
};

type Occurrence = (u16, u16, Option<u32>);

#[derive(Default)]
struct Active {
    env: Option<Env>,
    enabled: Vec<bool>,
    ranks: Vec<u16>,
}

pub(super) struct Conditional {
    declarations: Vec<Occurrence>,
    conditions: Vec<Cond>,
    active: RefCell<Active>,
    count: usize,
}

impl Conditional {
    pub fn ranks(&self, env: &Env) -> Ref<'_, [u16]> {
        if self.active.borrow().env.as_ref() != Some(env) {
            let mut active = self.active.borrow_mut();
            let mut changed = active.env.is_none();
            active.env = Some(*env);
            for (enabled, condition) in active.enabled.iter_mut().zip(&self.conditions) {
                let next = condition.eval(env);
                changed |= *enabled != next;
                *enabled = next;
            }
            if changed {
                active.ranks = order(self.count, &self.declarations, |i| {
                    active.enabled[i as usize]
                });
            }
        }
        Ref::map(self.active.borrow(), |a| a.ranks.as_slice())
    }
}

fn order(count: usize, declarations: &[Occurrence], enabled: impl Fn(u32) -> bool) -> Vec<u16> {
    let mut children = vec![Vec::new(); count + 1];
    let mut seen = vec![false; count + 1];
    for &(parent, id, cond) in declarations {
        if cond.is_none_or(&enabled) && !std::mem::replace(&mut seen[id as usize], true) {
            children[parent as usize].push(id);
        }
    }
    for list in &mut children {
        list.reverse();
    }
    let mut ranks = vec![0; count + 1];
    let mut next = 0;
    let mut stack = vec![0];
    while let Some(&node) = stack.last() {
        if let Some(child) = children[node].pop() {
            stack.push(child as usize);
        } else {
            stack.pop();
            if node != 0 {
                next += 1;
                ranks[node] = next;
            }
        }
    }
    ranks
}

pub(super) fn priority(ranks: &[u16], layer: u16) -> u16 {
    ranks.get(layer as usize).copied().unwrap_or(layer)
}

#[derive(Default)]
pub(super) struct Layers {
    named: HashMap<(u16, String), u16>,
    declarations: Vec<Occurrence>,
    pub conditional: Option<Rc<Conditional>>,
    pub current: u16,
    pub names: Vec<String>,
}

impl Layers {
    pub fn register(
        &mut self,
        name: Option<&LayerName>,
        condition: Option<u32>,
        diagnostics: &mut Vec<String>,
    ) -> u16 {
        let mut parent = self.current;
        let serial = self.names.len() + 1;
        let mut record = |part: String, named: bool| {
            let key = (parent, part);
            let id = if let Some(id) = self.named.get(&key).filter(|_| named) {
                *id
            } else {
                let id = self.insert(parent, &key.1, diagnostics);
                if named {
                    self.named.insert(key, id);
                }
                id
            };
            if id != 65534 {
                self.declarations.push((parent, id, condition));
            }
            parent = id;
        };
        if let Some(name) = name {
            for part in &name.0 {
                record(part.to_string(), true);
            }
        } else {
            record(format!("(anonymous {})", serial), false);
        }
        parent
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

    pub fn ranks(&self, env: &Env) -> Option<Ref<'_, [u16]>> {
        self.conditional.as_ref().map(|c| c.ranks(env))
    }

    pub fn finish(&mut self, conditions: &[Cond]) -> impl Fn(u16) -> u16 + use<> {
        let count = self.names.len();
        let ranks = order(count, &self.declarations, |_| true);
        let mut names = vec![String::new(); count];
        for (i, name) in self.names.drain(..).enumerate() {
            names[ranks[i + 1] as usize - 1] = name;
        }
        let rank = move |id| priority(&ranks, id);
        let mut used = Vec::new();
        for (parent, id, condition) in &mut self.declarations {
            *parent = rank(*parent);
            *id = rank(*id);
            if let Some(c) = condition {
                let cond = &conditions[*c as usize];
                *c = used.iter().position(|v| v == cond).unwrap_or_else(|| {
                    used.push(cond.clone());
                    used.len() - 1
                }) as u32;
            }
        }
        let conditional = (!used.is_empty()).then(|| {
            Rc::new(Conditional {
                declarations: std::mem::take(&mut self.declarations),
                active: RefCell::new(Active {
                    enabled: vec![false; used.len()],
                    ..Default::default()
                }),
                conditions: used,
                count,
            })
        });
        *self = Self {
            names,
            conditional,
            ..Default::default()
        };
        rank
    }
}

use super::RuleEntry;

use lightningcss::{
    declaration::DeclarationBlock,
    properties::{CSSWideKeyword, Property},
    rules::CssRule,
    traits::IntoOwned,
};
use std::collections::HashSet;

fn reset(p: &Property) -> bool {
    match p {
        Property::All(CSSWideKeyword::RevertLayer) => true,
        Property::Unparsed(p) => crate::mapper::single_ident_is(&p.value, "revert-layer"),
        Property::Custom(p) => crate::mapper::single_ident_is(&p.value, "revert-layer"),
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct Rollback {
    names: HashSet<String>,
    blocks: HashMap<u32, Rc<DeclarationBlock<'static>>>,
    resets: HashSet<u32>,
}

impl Rollback {
    fn discover(&mut self, rules: &[CssRule]) {
        for rule in rules {
            let block = match rule {
                CssRule::Style(r) => {
                    self.discover(&r.rules.0);
                    &r.declarations
                }
                CssRule::NestedDeclarations(r) => &r.declarations,
                _ => {
                    self.discover(match rule {
                        CssRule::LayerBlock(r) => &r.rules.0,
                        CssRule::Media(r) => &r.rules.0,
                        CssRule::Supports(r) => &r.rules.0,
                        CssRule::Container(r) => &r.rules.0,
                        CssRule::StartingStyle(r) => &r.rules.0,
                        _ => continue,
                    });
                    continue;
                }
            };
            for (p, _) in block.iter().filter(|(p, _)| reset(p)) {
                self.names.insert(p.property_id().name().to_owned());
            }
        }
    }

    pub fn from_sheets(sheets: &[crate::ParsedSheet]) -> Option<Box<Self>> {
        let mut result = Self::default();
        for parsed in sheets {
            if let Some(sheet) = &parsed.sheet {
                result.discover(&sheet.rules.0);
            }
        }
        (!result.names.is_empty()).then(|| Box::new(result))
    }

    pub fn record(&mut self, rules: std::ops::Range<u32>, block: &DeclarationBlock) {
        if rules.is_empty()
            || !(self.names.contains("all")
                || block
                    .iter()
                    .any(|(p, _)| self.names.contains(p.property_id().name())))
        {
            return;
        }
        if block.iter().any(|(p, _)| reset(p)) {
            self.resets.extend(rules.clone());
        }
        let block = Rc::new(block.clone().into_owned());
        for i in rules {
            self.blocks.insert(i, block.clone());
        }
    }

    pub fn apply(&self, rules: &[&RuleEntry], ranks: &[u16]) -> Vec<(usize, RuleEntry)> {
        if !rules.iter().any(|r| self.resets.contains(&r.index)) {
            return Vec::new();
        }
        let mut changed = HashMap::<usize, DeclarationBlock<'static>>::new();
        for important in [false, true] {
            for rule in super::cascade(rules, important).filter(|r| self.resets.contains(&r.index))
            {
                let source = &self.blocks[&rule.index];
                for (offset, (prop, _)) in source
                    .iter()
                    .filter(|(_, imp)| *imp == important)
                    .enumerate()
                    .filter(|(_, (p, _))| reset(p))
                {
                    let id = prop.property_id();
                    let matches = |p: &Property| {
                        p.property_id() == id
                            || (id.name() == "all" && !p.property_id().name().starts_with("--"))
                    };
                    let mut fallback = Vec::new();
                    for (i, other) in rules.iter().enumerate() {
                        let Some(original) = self.blocks.get(&other.index) else {
                            continue;
                        };
                        if other.pseudo != rule.pseudo {
                            continue;
                        }
                        let block = changed.get(&i).unwrap_or(original);
                        let same = other.ancestor == rule.ancestor && other.states == rule.states;
                        let layer = priority(ranks, other.layer);
                        let target = priority(ranks, rule.layer);
                        if layer < target {
                            if !same && other.states == 0 && other.ancestor.is_none() {
                                fallback.extend(
                                    block
                                        .declarations
                                        .iter()
                                        .filter(|p| matches(p) && !reset(p))
                                        .cloned(),
                                );
                            }
                            continue;
                        }
                        if !same || (!important && layer != target) {
                            continue;
                        }
                        let earlier = other.sort_key(ranks) <= rule.sort_key(ranks);
                        if !block.iter().any(|(p, _)| matches(p)) {
                            continue;
                        }
                        let filtered = changed.entry(i).or_insert_with(|| (**original).clone());
                        if important {
                            filtered.declarations.retain(|p| !matches(p));
                        }
                        if layer != target || earlier {
                            let list = if important {
                                &mut filtered.important_declarations
                            } else {
                                &mut filtered.declarations
                            };
                            if other.index == rule.index {
                                // Earlier rollbacks may have shortened this block.
                                let end = list
                                    .iter()
                                    .position(|p| p == prop)
                                    .map_or(offset, |n| n + 1)
                                    .min(list.len());
                                let kept = list
                                    .drain(..end)
                                    .filter(|p| !matches(p))
                                    .chain(fallback.drain(..))
                                    .collect::<Vec<_>>();
                                list.splice(..0, kept);
                            } else {
                                list.retain(|p| !matches(p));
                            }
                        }
                    }
                }
            }
        }
        changed
            .into_iter()
            .map(|(i, block)| {
                let mut filtered = rules[i].clone();
                filtered.set_declarations(&crate::mapper::convert_block(&block));
                (i, filtered)
            })
            .collect()
    }
}
