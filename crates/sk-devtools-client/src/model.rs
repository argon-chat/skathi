use serde_json::Value;
use sk_devtools_proto::{
    network::Entry,
    reply::{LogEntry, Tree, Windows},
    TreeEvent,
};
use std::collections::{HashSet, VecDeque};

pub const INITIAL_DEPTH: usize = 4;
pub const MAX_DEPTH: usize = 48;
pub const MAX_LOGS: usize = 2000;

pub fn find(node: &Tree, id: u32) -> Option<&Tree> {
    if node.id == id {
        return Some(node);
    }
    node.children.iter().flatten().find_map(|n| find(n, id))
}

fn find_mut(node: &mut Tree, id: u32) -> Option<&mut Tree> {
    if node.id == id {
        return Some(node);
    }
    node.children
        .iter_mut()
        .flatten()
        .find_map(|n| find_mut(n, id))
}

fn prune(node: &mut Tree, ids: &HashSet<u32>) {
    node.children
        .retain(|n| n.as_ref().is_none_or(|n| !ids.contains(&n.id)));
    for child in node.children.iter_mut().flatten() {
        prune(child, ids)
    }
}

#[derive(Default)]
pub struct Model {
    pub root: Option<Tree>,
    pub seq: Option<u64>,
    pub windows: Option<Windows>,
    pub logs: VecDeque<LogEntry>,
    pub requests: VecDeque<Entry>,
    pub perf: VecDeque<Value>,
    pub status: String,
    pub next_log: u64,
    /// Whether the log outlives `console.clear()` and a restart of the app.
    pub preserve: bool,
}

#[derive(Debug, PartialEq)]
pub enum Update {
    Reset,
    Changed(Vec<u32>),
    Restyled,
    Refetch,
    None,
}
impl Model {
    pub fn tree(&mut self, event: TreeEvent) -> Update {
        match event {
            TreeEvent::Tree { seq, root } => {
                self.seq = Some(seq);
                self.root = root;
                Update::Reset
            }
            TreeEvent::Restyled { seq } if Some(seq) == self.seq => Update::Restyled,
            TreeEvent::Diff {
                seq,
                added,
                removed,
                moved,
                changed,
            } if self.seq.and_then(|s| s.checked_add(1)) == Some(seq) => {
                let Some(root) = self.root.as_mut() else {
                    return self.invalidate();
                };
                let detach = removed
                    .iter()
                    .copied()
                    .chain(added.iter().chain(&moved).map(|p| p.node.id))
                    .collect();
                prune(root, &detach);
                let mut placements: Vec<_> = added.into_iter().chain(moved).collect();
                placements.sort_by_key(|p| (p.parent, p.index));
                // A moved ancestor's snapshot already contains its newly placed descendants.
                while !placements.is_empty() {
                    let count = placements.len();
                    let mut pending = Vec::new();
                    for p in placements {
                        if find(root, p.node.id).is_some() {
                            continue;
                        }
                        let Some(parent) = find_mut(root, p.parent) else {
                            pending.push(p);
                            continue;
                        };
                        if p.index > parent.children.len() {
                            return self.invalidate();
                        }
                        parent.children.insert(p.index, Some(p.node));
                    }
                    if pending.len() == count {
                        return self.invalidate();
                    }
                    placements = pending;
                }
                for mut row in changed {
                    let Some(old) = find_mut(root, row.id) else {
                        return self.invalidate();
                    };
                    if row.truncated.is_none() {
                        row.children = std::mem::take(&mut old.children)
                    }
                    *old = row;
                }
                self.seq = Some(seq);
                Update::Changed(removed)
            }
            _ => self.invalidate(),
        }
    }
    pub fn invalidate(&mut self) -> Update {
        self.seq = None;
        self.root = None;
        Update::Refetch
    }
    pub fn subtree(&mut self, row: Tree) {
        if let Some(node) = self.root.as_mut().and_then(|r| find_mut(r, row.id)) {
            *node = row
        }
    }
    pub fn ingest(
        &mut self,
        stream: &str,
        mut payload: Value,
    ) -> Result<Update, serde_json::Error> {
        match stream {
            "tree" | "tree-diff" | "restyled" => {
                return Ok(self.tree(serde_json::from_value(payload)?))
            }
            "resync" => return Ok(self.invalidate()),
            "windows" => self.windows = Some(serde_json::from_value(payload)?),
            "logs" => {
                if let Some(status) = payload["status"].as_str() {
                    self.status = status.into()
                }
                let entries: Vec<LogEntry> = serde_json::from_value(payload["entries"].take())?;
                for entry in entries {
                    if entry.seq >= self.next_log {
                        self.next_log = entry.seq + 1;
                        self.log(entry);
                    }
                }
            }
            "net" => {
                let entries: Vec<Entry> = serde_json::from_value(payload["entries"].take())?;
                for entry in entries {
                    let Entry::Row(row) = &entry else {
                        self.requests.push_back(entry);
                        continue;
                    };
                    let known = self
                        .requests
                        .iter()
                        .rposition(|e| matches!(e,Entry::Row(previous) if previous.seq==row.seq));
                    match known {
                        Some(i) => self.requests[i] = entry,
                        None => self.requests.push_back(entry),
                    }
                }
                self.requests
                    .drain(..self.requests.len().saturating_sub(1000));
            }
            "perf" => {
                self.perf.push_back(payload);
                if self.perf.len() > 120 {
                    self.perf.pop_front();
                }
            }
            "status" => self.status = payload["text"].as_str().unwrap_or_default().into(),
            _ => {}
        }
        Ok(Update::None)
    }
    pub fn log(&mut self, entry: LogEntry) {
        if !self.preserve {
            match entry.kind.as_str() {
                "reload" => self.logs.clear(),
                "clear" => self.logs.retain(|l| l.source != entry.source),
                _ => {}
            }
        }
        self.logs.push_back(entry);
        if self.logs.len() > MAX_LOGS {
            self.logs.pop_front();
        }
    }
}
