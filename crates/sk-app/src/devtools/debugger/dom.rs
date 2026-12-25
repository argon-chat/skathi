//! Breakpoints at the window's elements: script stops before it changes one.

use super::{announce_state, attach, debugger, here, settle, shared, Owner};
use sk_devtools_proto::debug as proto;
use sk_devtools_proto::request::Debug;
use sk_tree::devtools::{node_info, query, selector_of};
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

fn waits_for(selector: &str) -> Option<String> {
    Some(format!("waits for an element that matches `{selector}`"))
}

thread_local! {
    /// What script is about to change, with the name of an attribute, for the pause that begins.
    pub(super) static CHANGE: RefCell<Option<(proto::DomBreakpoint, Option<String>)>> =
        const { RefCell::new(None) };
}

/// Has the tree tell of what the breakpoints are for, and of nothing without one.
pub(super) fn watch() {
    let (watches, lookout) = {
        let shared = shared();
        let lookout = shared.dom.iter().any(|entry| entry.wire.waits);
        let live = shared.dom.iter().filter(|entry| entry.wire.note.is_none());
        let watches = live.filter_map(|entry| {
            let mut parts = PARTS.iter();
            Some(Watch {
                number: entry.wire.breakpoint,
                node: entry.wire.node,
                part: parts.find(|(name, _)| *name == entry.wire.on)?.1,
            })
        });
        (watches.collect(), lookout)
    };
    let callbacks = Callbacks {
        reached,
        freed,
        // [`look`] follows once script is off the stack.
        changes: super::super::signal_reads,
    };
    dom_watch::set(watches, lookout, callbacks);
}

/// Looks for the elements that breakpoints wait for, if the tree has changed since.
pub(super) fn look() {
    if !dom_watch::changed() {
        return;
    }
    let waiting: Vec<(u32, String)> = {
        let shared = shared();
        let waiting = shared.dom.iter().filter(|entry| entry.wire.waits);
        let named =
            waiting.filter_map(|entry| Some((entry.wire.breakpoint, entry.wire.selector.clone()?)));
        named.collect()
    };
    let mut any = false;
    for (number, selector) in waiting {
        let found = super::super::resolve_one(&selector, None).ok();
        let Some(info) = found.and_then(node_info) else {
            continue;
        };
        let mut shared = shared();
        let mut all = shared.dom.iter_mut().map(|entry| &mut entry.wire);
        if let Some(wire) = all.find(|wire| wire.breakpoint == number) {
            (wire.node, wire.label) = (info.id, label(&info));
            (wire.waits, wire.note) = (false, None);
            any = true;
        }
    }
    if any {
        watch();
        announce_state();
    }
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

/// Every element of the page goes, and the breakpoints look for theirs in the next page.
pub(super) fn page_ends() {
    let mut any = false;
    for Entry { wire, .. } in &mut shared().dom {
        wire.note = match &wire.selector {
            Some(selector) => waits_for(selector),
            None => Some(GONE.into()),
        };
        (wire.node, wire.waits) = (0, wire.selector.is_some());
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
            let selector = selector.as_deref().unwrap_or_default();
            match super::super::resolve_one(selector, None) {
                Err(_) if args.wait == Some(true) && query(selector).is_ok() => 0,
                found => found?,
            }
        }
    };
    let (label, selector) = if node == 0 {
        let selector = args.selector.clone();
        (selector.clone().unwrap_or_default(), selector)
    } else {
        let info = node_info(node).ok_or_else(|| format!("node {node} is gone"))?;
        if info.kind != "element" {
            return Err(format!("node {node} is no element: name the one around it"));
        }
        let selector = args.selector.clone().or_else(|| selector_of(node));
        (label(&info), selector)
    };
    attach()?;
    let wire = {
        let mut shared = shared();
        let known = shared.dom.iter().find(|entry| {
            let wire = &entry.wire;
            let same = match node {
                0 => wire.waits && wire.selector == selector,
                _ => wire.node == node && wire.note.is_none(),
            };
            entry.owner == owner && wire.on == on && same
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
                label,
                on: on.into(),
                note: selector
                    .as_deref()
                    .filter(|_| node == 0)
                    .and_then(waits_for),
                waits: node == 0,
                selector,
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
