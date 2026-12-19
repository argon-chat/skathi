use super::{connection::Output, dump, proto};
use sk_tree::devtools::{position, root_id, Change};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Subscription {
    depth: usize,
    seq: Option<u64>,
    root: u32,
}

impl Subscription {
    pub fn new(depth: Option<f64>) -> Self {
        Self {
            depth: depth.unwrap_or(6.).clamp(0., 256.) as usize,
            ..Default::default()
        }
    }

    pub fn publish(&mut self, out: &Output, seq: u64, changes: Option<&[Change]>) {
        let root = root_id();
        if self.seq == Some(seq) && root == self.root {
            return;
        }
        let previous = self.seq.replace(seq);
        let same_root = self.root == root;
        self.root = root;
        let Some(changes) =
            changes.filter(|_| same_root && previous.and_then(|s| s.checked_add(1)) == Some(seq))
        else {
            out.event(proto::to_wire(&proto::TreeEvent::Tree {
                seq,
                root: dump(root, self.depth as i32),
            }));
            return;
        };
        let mut inserted = BTreeMap::new();
        let mut updated = BTreeSet::new();
        let mut removed = BTreeSet::new();
        let mut restyled = changes.is_empty();
        for &change in changes {
            match change {
                Change::Created(_) => {}
                Change::Inserted {
                    id,
                    parent,
                    old_parent,
                    ..
                } => {
                    inserted.entry(id).or_insert(old_parent);
                    updated.extend([parent, old_parent]);
                }
                Change::Removed { id, parent } => {
                    let old = inserted.remove(&id).unwrap_or(parent);
                    if self.visible(old).is_some_and(|d| d < self.depth) {
                        removed.insert(id);
                    }
                    updated.insert(parent);
                }
                Change::Props(id) | Change::Classes(id) | Change::Text(id) => {
                    updated.insert(id);
                }
                Change::Restyled => restyled = true,
            }
        }
        let mut added = Vec::new();
        let mut moved = Vec::new();
        for (&id, &old) in &inserted {
            let from = self.visible(old).filter(|d| *d < self.depth);
            let Some((parent, index, depth)) = position(id).filter(|p| p.2 <= self.depth) else {
                if from.is_some() {
                    removed.insert(id);
                }
                continue;
            };
            let mut ancestor = parent;
            let mut nested = false;
            while ancestor != root {
                if inserted.contains_key(&ancestor) {
                    nested = true;
                    break;
                }
                let Some((p, _, _)) = position(ancestor) else {
                    break;
                };
                ancestor = p;
            }
            if nested && from.is_none() {
                continue;
            }
            let Some(node) = dump(id, (self.depth - depth) as i32) else {
                continue;
            };
            let entry = proto::Placement {
                parent,
                index,
                node,
            };
            if from.is_some() {
                moved.push(entry)
            } else {
                added.push(entry)
            }
        }
        let changed = updated
            .into_iter()
            .filter_map(|id| {
                if inserted.contains_key(&id) {
                    return None;
                }
                let depth = self.visible(id)?;
                let mut row = dump(id, 0)?;
                if depth < self.depth {
                    row.truncated = None;
                }
                Some(row)
            })
            .collect();
        out.event(proto::to_wire(&proto::TreeEvent::Diff {
            seq,
            added,
            removed: removed.into_iter().collect(),
            moved,
            changed,
        }));
        if restyled {
            out.event(proto::to_wire(&proto::TreeEvent::Restyled { seq }));
        }
    }

    fn visible(&self, id: u32) -> Option<usize> {
        if id == 0 {
            return None;
        }
        if id == self.root {
            return Some(0);
        }
        position(id).map(|p| p.2).filter(|d| *d <= self.depth)
    }
}

#[test]
fn subscriber_gets_a_base_and_only_visible_subtrees() {
    sk_runtime::testing::on_js_thread(|| {
        sk_runtime::JsRuntime::with(|rt| {
            sk_tree::install(rt);
            let run = |code| {
                rt.ctx().eval(code).unwrap();
                sk_tree::flush_changes();
            };
            run("globalThis.__diffRoot = __sk_create_root()");
            let out = Output::default();
            let mut sub = Subscription::new(Some(1.));
            let take = || sk_tree::devtools::changes(true, sk_tree::tree_revision());
            take();
            sub.publish(&out, 10, None);
            assert_eq!(out.take_event()["event"], "tree");
            run("globalThis.__diffParent = __sk_create_element(__sk_intern('div')); globalThis.__diffText = __sk_create_text(); __sk_insert(__diffText,__diffParent,0); __sk_insert(__diffParent,__diffRoot,0)");
            sub.publish(&out, 11, take().as_deref());
            let diff = out.take_event();
            assert_eq!(diff["event"], "tree-diff");
            assert_eq!(diff["added"].as_array().unwrap().len(), 1);
            assert_eq!(diff["added"][0]["node"]["truncated"], 1);
            run("__sk_insert(__diffText, __diffRoot, __diffParent)");
            sub.publish(&out, 12, take().as_deref());
            let diff = out.take_event();
            assert_eq!(diff["added"][0]["index"], 0);
            run("__sk_insert(__diffText,__diffRoot,0)");
            sub.publish(&out, 13, take().as_deref());
            assert_eq!(out.take_event()["moved"][0]["index"], 1);
            run("__sk_remove(__diffText)");
            sub.publish(&out, 14, take().as_deref());
            assert_eq!(out.take_event()["removed"].as_array().unwrap().len(), 1);
            run("__sk_insert(__sk_create_anchor(),__diffRoot,0)");
            sub.publish(&out, 16, take().as_deref());
            assert_eq!(out.take_event()["event"], "tree");
            sk_tree::devtools::changes(false, 0);
            run("__sk_remove(__diffRoot); delete globalThis.__diffRoot; delete globalThis.__diffParent; delete globalThis.__diffText");
        });
    });
}
