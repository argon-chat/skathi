//! vue-native fork: branches of the accessibility tree that an element keeps itself, such as the
//! things in a picture it draws. A draw describes the whole page to the platform again; of a branch
//! it sends what changed, and between two draws a branch is sent by itself.

use super::{A11y, ROOT_NODE_ID};
use crate::support::collections::FxHashSet;
use crate::{App, Window};
use accesskit::{Action, Node, NodeId, TreeUpdate};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// Answers an action on a node: whether the node is one of the branch.
pub type VnA11yAct = Rc<dyn Fn(NodeId, Action, &mut Window, &mut App) -> bool>;

/// A branch of the accessibility tree, below the node of the element that keeps it.
pub struct VnA11yBranch {
    /// Its topmost node, which is always among the nodes sent.
    pub root: NodeId,
    /// The node of it that is focused while the element itself has the keyboard.
    pub focus: Option<NodeId>,
    pub act: VnA11yAct,
}

struct Kept {
    branch: VnA11yBranch,
    /// The node of the element.
    owner: NodeId,
}

#[derive(Default)]
pub(crate) struct Branches {
    /// Those of the last frame.
    kept: Vec<Kept>,
    /// What this frame sends of them.
    nodes: Vec<(NodeId, Node)>,
    /// The roots of those the platform has.
    held: FxHashSet<NodeId>,
    /// How often the platform asked for a tree. Each time it starts from an empty one, which may
    /// happen on another thread at any moment.
    pub(crate) activations: Arc<AtomicU64>,
    /// `activations` as the frame began.
    activation: u64,
}

impl Branches {
    pub(crate) fn begin_frame(&mut self) {
        self.kept.clear();
        self.nodes.clear();
        let activation = self.activations.load(Ordering::SeqCst);
        if std::mem::replace(&mut self.activation, activation) != activation {
            self.held.clear();
        }
    }

    /// Puts the nodes of this frame into `update`, after its other nodes were checked: a branch may
    /// name nodes that only the platform has.
    pub(crate) fn finish(&mut self, update: &mut TreeUpdate) {
        for (id, node) in std::mem::take(&mut self.nodes) {
            let is_root = self.kept.iter().any(|k| k.branch.root == id);
            let known = is_root.then(|| update.nodes.iter_mut().find(|(known, _)| *known == id));
            match known.flatten() {
                Some((_, known)) => *known = node,
                None => update.nodes.push((id, node)),
            }
        }
        update.focus = self.focus(update.focus);
    }

    fn focus(&self, focus: NodeId) -> NodeId {
        let mut kept = self.kept.iter();
        let focused = kept.find(|k| k.owner == focus);
        focused.and_then(|k| k.branch.focus).unwrap_or(focus)
    }
}

impl A11y {
    /// The node with the focus, with a branch's own node in place of its element's.
    fn branch_focus(&self) -> NodeId {
        let focus = self.nodes.active_descendant.or(self.nodes.focus);
        self.branches.focus(focus.unwrap_or(ROOT_NODE_ID))
    }
}

impl Window {
    /// Puts a branch below the node of the element being prepainted. `describe` returns its nodes.
    /// It is told whether the platform still has the branch as it was last sent; then what did not
    /// change may be left out.
    pub fn vn_a11y_branch(
        &mut self,
        branch: VnA11yBranch,
        describe: impl FnOnce(bool) -> Vec<(NodeId, Node)>,
    ) {
        if !self.a11y.is_active() {
            return;
        }
        let owner = self.a11y.nodes.current_id();
        let place = Node::new(accesskit::Role::GenericContainer);
        if !self.a11y.nodes.push_leaf(branch.root, place) {
            return;
        }
        let branches = &mut self.a11y.branches;
        let nodes = describe(branches.held.contains(&branch.root));
        branches.nodes.extend(nodes);
        branches.kept.push(Kept { branch, owner });
    }

    /// Sends what changed in a branch since it was last sent, outside a draw. `false` when the
    /// platform does not have the branch: then the next draw describes it anew.
    pub fn vn_a11y_update(
        &mut self,
        root: NodeId,
        focus: Option<NodeId>,
        nodes: Vec<(NodeId, Node)>,
    ) -> bool {
        let branches = &mut self.a11y.branches;
        if !branches.held.contains(&root) {
            return false;
        }
        let Some(kept) = branches.kept.iter_mut().find(|k| k.branch.root == root) else {
            return false;
        };
        kept.branch.focus = focus;
        let update = TreeUpdate {
            nodes,
            tree: None,
            tree_id: accesskit::TreeId::ROOT,
            focus: self.a11y.branch_focus(),
        };
        self.vn_send_a11y(update)
    }

    /// Hands `update` to the platform, if that still has the tree the update was made for.
    pub(crate) fn vn_send_a11y(&mut self, update: TreeUpdate) -> bool {
        let branches = &self.a11y.branches;
        let (activations, activation) = (branches.activations.clone(), branches.activation);
        let sent = Rc::new(Cell::new(false));
        let arrived = sent.clone();
        self.platform_window.a11y_tree_update(Box::new(move || {
            if activations.load(Ordering::SeqCst) == activation {
                arrived.set(true);
                return update;
            }
            // It asked again meanwhile, and a draw is on its way.
            TreeUpdate {
                nodes: vec![(ROOT_NODE_ID, Node::new(accesskit::Role::Window))],
                tree: Some(accesskit::Tree::new(ROOT_NODE_ID)),
                tree_id: accesskit::TreeId::ROOT,
                focus: ROOT_NODE_ID,
            }
        }));
        let sent = sent.get();
        if !sent {
            self.a11y.branches.held.clear();
        }
        sent
    }

    /// Sends the tree of a frame.
    pub(crate) fn vn_send_a11y_frame(&mut self, update: TreeUpdate) {
        if self.vn_send_a11y(update) {
            let branches = &mut self.a11y.branches;
            branches.held.clear();
            let roots = branches.kept.iter().map(|k| k.branch.root);
            branches.held.extend(roots);
        }
    }

    /// Whether a branch took the action.
    pub(crate) fn vn_act_on_branch(&mut self, node: NodeId, action: Action, cx: &mut App) -> bool {
        let kept = self.a11y.branches.kept.iter();
        let acts: Vec<VnA11yAct> = kept.map(|k| k.branch.act.clone()).collect();
        acts.iter().any(|act| act(node, action, self, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(root: NodeId, focus: Option<NodeId>) -> VnA11yBranch {
        VnA11yBranch {
            root,
            focus,
            act: Rc::new(|_, _, _, _| false),
        }
    }

    #[test]
    fn a_branch_replaces_its_place_and_may_name_nodes_sent_before() {
        let (owner, root, old) = (NodeId(1), NodeId(2), NodeId(3));
        let mut branches = Branches::default();
        branches.begin_frame();
        branches.kept.push(Kept {
            branch: branch(root, Some(old)),
            owner,
        });
        let mut top = Node::new(accesskit::Role::GenericContainer);
        top.push_child(old);
        branches.nodes.push((root, top));
        let node = || Node::new(accesskit::Role::GenericContainer);
        let mut update = TreeUpdate {
            nodes: vec![(owner, node()), (root, node())],
            tree: None,
            tree_id: accesskit::TreeId::ROOT,
            focus: owner,
        };
        branches.finish(&mut update);
        assert_eq!(update.nodes.len(), 2);
        assert_eq!(update.nodes[1].1.children(), [old]);
        assert_eq!(update.focus, old);
        assert_eq!(branches.focus(ROOT_NODE_ID), ROOT_NODE_ID);
    }

    #[test]
    fn a_tree_asked_for_again_holds_no_branch() {
        let mut branches = Branches::default();
        branches.begin_frame();
        branches.held.insert(NodeId(2));
        branches.begin_frame();
        assert!(branches.held.contains(&NodeId(2)));
        branches.activations.fetch_add(1, Ordering::SeqCst);
        branches.begin_frame();
        assert!(branches.held.is_empty());
    }
}
