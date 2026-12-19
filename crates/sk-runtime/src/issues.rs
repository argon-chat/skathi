//! Advisories as findings for the devtools Issues panel: one entry per finding, with the nodes it
//! was seen on. Off until a devtools host turns it on, so a release host keeps nothing.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Css,
    Compat,
    Deprecation,
}

#[derive(Clone, Debug)]
pub struct Issue {
    pub kind: Kind,
    pub key: String,
    pub message: String,
    pub nodes: BTreeSet<u32>,
    /// Reports that named no node.
    pub unattached: u32,
}

const MAX_ISSUES: usize = 2000;
const MAX_NODES: usize = 1000;

static ON: AtomicBool = AtomicBool::new(false);
static REVISION: AtomicU64 = AtomicU64::new(0);
static ISSUES: Mutex<Option<Registry>> = Mutex::new(None);

#[derive(Default)]
struct Registry {
    list: Vec<Issue>,
    index: HashMap<String, usize>,
}

pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Bumped whenever a finding or a node is new.
pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

pub fn report(kind: Kind, key: &str, message: impl FnOnce() -> String, node: Option<u32>) {
    if !enabled() {
        return;
    }
    let mut slot = ISSUES.lock().unwrap_or_else(|e| e.into_inner());
    let registry = slot.get_or_insert_with(Registry::default);
    let fresh = match registry.index.get(key) {
        Some(&i) => {
            let issue = &mut registry.list[i];
            match node {
                Some(id) if issue.nodes.len() < MAX_NODES => issue.nodes.insert(id),
                Some(_) => false,
                None => {
                    issue.unattached = issue.unattached.saturating_add(1);
                    false
                }
            }
        }
        None if registry.list.len() >= MAX_ISSUES => false,
        None => {
            let message = message();
            let kind = if kind != Kind::Css && message.contains(" is deprecated") {
                Kind::Deprecation
            } else {
                kind
            };
            registry.index.insert(key.to_owned(), registry.list.len());
            registry.list.push(Issue {
                kind,
                key: key.to_owned(),
                message,
                nodes: node.into_iter().collect(),
                unattached: u32::from(node.is_none()),
            });
            true
        }
    };
    if fresh {
        REVISION.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn snapshot() -> Vec<Issue> {
    ISSUES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|r| r.list.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_finding_collects_its_nodes_once_each() {
        enable();
        let before = revision();
        for node in [7, 7, 9, 7] {
            report(
                Kind::Compat,
                "issues-test-key",
                || "probe".into(),
                Some(node),
            );
        }
        report(Kind::Compat, "issues-test-key", || unreachable!(), None);
        let issue = snapshot()
            .into_iter()
            .find(|i| i.key == "issues-test-key")
            .unwrap();
        assert_eq!(issue.nodes.into_iter().collect::<Vec<_>>(), [7, 9]);
        assert_eq!(issue.unattached, 1);
        assert_eq!(revision() - before, 2);
        report(
            Kind::Compat,
            "issues-test-old",
            || "appHost.on is deprecated: use x".into(),
            None,
        );
        assert!(snapshot()
            .iter()
            .any(|i| i.key == "issues-test-old" && i.kind == Kind::Deprecation));
    }
}
