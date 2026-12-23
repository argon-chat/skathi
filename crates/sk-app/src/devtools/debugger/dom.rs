//! Breakpoints at the window's elements: script stops before it changes one.

use super::{announce_state, attach, debugger, here, settle, shared, Owner};
use sk_devtools_proto::debug as proto;
use sk_devtools_proto::request::Debug;
use sk_tree::devtools::node_info;
use sk_tree::dom_watch::{self, Callbacks, Part, Watch};
use std::cell::RefCell;

pub(super) struct Entry {
    pub owner: Owner,
    pub wire: proto::DomBreakpoint,
}

const PARTS: [(&str, Part); 3] = [
    ("children", Part::Children),
    ("attributes", Part::Attributes),
    ("removal", Part::Removal),
];

const GONE: &str =
    "the element is gone from the app. Set the breakpoint again on the one in its place";

thread_local! {
    /// What script is about to change, with the name of an attribute, for the pause that begins.
    pub(super) static CHANGE: RefCell<Option<(proto::DomBreakpoint, Option<String>)>> =
        const { RefCell::new(None) };
}

/// Has the tree tell of what the breakpoints are for, and of nothing without one.
pub(super) fn watch() {
    let watches = {
        let shared = shared();
        let live = shared.dom.iter().filter(|entry| entry.wire.note.is_none());
        let watches = live.filter_map(|entry| {
            let mut parts = PARTS.iter();
            Some(Watch {
                number: entry.wire.breakpoint,
                node: entry.wire.node,
                part: parts.find(|(name, _)| *name == entry.wire.on)?.1,
            })
        });
        watches.collect()
    };
    dom_watch::set(watches, Callbacks { reached, freed });
}

fn reached(number: u32, attribute: Option<&str>) {
    let entry = {
        let shared = shared();
        let mut all = shared.dom.iter().map(|entry| &entry.wire);
        all.find(|at| at.breakpoint == number).cloned()
    };
    if let (Some(debugger), Some(entry)) = (debugger(), entry) {
        CHANGE.set(Some((entry, attribute.map(str::to_owned))));
        debugger.break_here();
        CHANGE.take();
    }
}

fn freed(number: u32) {
    let mut shared = shared();
    let mut all = shared.dom.iter_mut();
    if let Some(entry) = all.find(|entry| entry.wire.breakpoint == number) {
        entry.wire.note = Some(GONE.into());
        drop(shared);
        announce_state();
    }
}

/// Every element of the page goes.
pub(super) fn page_ends() {
    let mut any = false;
    for entry in &mut shared().dom {
        entry.wire.note = Some(GONE.into());
        any = true;
    }
    if any {
        watch();
        announce_state();
    }
}

fn label(node: &sk_tree::devtools::NodeInfo) -> String {
    let id = node.props.iter().find(|(name, _)| name == "id");
    let id = id.map(|(_, id)| format!("#{id}")).unwrap_or_default();
    let classes = node.classes.iter().take(3).map(|class| format!(".{class}"));
    format!("{}{id}{}", node.tag, classes.collect::<String>())
}

pub(super) fn set_breakpoint(args: &Debug, owner: Owner) -> Result<proto::DomBreakpoint, String> {
    if !here().is_main() {
        return Err("only the window has elements: leave out `context`".into());
    }
    let on = args.on.as_deref().unwrap_or_default();
    if !PARTS.iter().any(|(name, _)| *name == on) {
        return Err("break at an element needs `on`: children, attributes or removal".into());
    }
    let node = match (args.node, &args.selector) {
        (Some(node), _) => node as u32,
        (None, selector) => {
            super::super::resolve_one(selector.as_deref().unwrap_or_default(), None)?
        }
    };
    let info = node_info(node).ok_or_else(|| format!("node {node} is gone"))?;
    if info.kind != "element" {
        return Err(format!("node {node} is no element: name the one around it"));
    }
    attach()?;
    let wire = {
        let mut shared = shared();
        let known = shared.dom.iter().find(|entry| {
            let wire = &entry.wire;
            entry.owner == owner && wire.node == node && wire.on == on && wire.note.is_none()
        });
        if let Some(known) = known {
            return Ok(known.wire.clone());
        }
        let live = shared.live(&owner).map(|_| ());
        live.map(|()| {
            shared.last_breakpoint += 1;
            let wire = proto::DomBreakpoint {
                breakpoint: shared.last_breakpoint,
                session: owner.name(),
                node,
                label: label(&info),
                on: on.into(),
                note: None,
            };
            shared.dom.push(Entry {
                owner,
                wire: wire.clone(),
            });
            wire
        })
    };
    settle();
    wire
}
