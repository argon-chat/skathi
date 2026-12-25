//! Breakpoints at elements: the app stops before script changes one. They are saved by a selector,
//! since an element has another number in the next run.

use super::*;
use crate::editing::MenuItem;

/// What of an element, its name in the protocol and in the menu.
pub const PARTS: [(&str, &str); 3] = [
    ("children", "child changes"),
    ("attributes", "attribute changes"),
    ("removal", "removal"),
];

#[derive(Clone, Debug)]
pub struct ElementStop {
    pub id: u64,
    /// 0 until the app has found it by the selector.
    pub node: u32,
    pub selector: Option<String>,
    pub on: &'static str,
    pub label: String,
    pub active: bool,
    /// Off only because its element went, so that the next run starts with it on.
    pub gone: bool,
    pub set: Option<u32>,
    pub problem: Option<String>,
}
impl ElementStop {
    pub fn detail(&self) -> &'static str {
        let found = PARTS.iter().find(|(on, _)| *on == self.on);
        found.map_or("", |(_, name)| name)
    }
    fn found(&mut self, now: &proto::DomBreakpoint) {
        self.node = now.node;
        self.problem = now.note.as_deref().map(sentence);
        if !now.waits {
            self.label.clone_from(&now.label)
        }
    }
    /// It is no longer in the app, or the app is another one.
    pub fn unset(&mut self) {
        (self.set, self.problem, self.node) = (None, None, 0);
        self.active |= std::mem::take(&mut self.gone);
    }
}

pub fn to_json(stops: &[ElementStop]) -> Value {
    let stops = stops.iter().filter(|stop| stop.selector.is_some());
    let one = |stop: &ElementStop| {
        json!({
            "selector": stop.selector, "on": stop.on, "label": stop.label,
            "active": stop.active || stop.gone,
        })
    };
    stops.map(one).collect()
}
pub fn from_json(saved: &Value) -> Vec<ElementStop> {
    let one = |v: &Value| {
        let on = PARTS.iter().find(|(on, _)| v["on"] == *on)?.0;
        let selector = v["selector"].as_str()?;
        Some(ElementStop {
            id: 0,
            node: 0,
            on,
            label: v["label"].as_str().unwrap_or(selector).into(),
            selector: Some(selector.into()),
            active: v["active"] != false,
            gone: false,
            set: None,
            problem: None,
        })
    };
    array(saved).iter().filter_map(one).collect()
}

/// What a pause before such a change says.
pub fn about(change: &proto::DomBreakpoint, attribute: Option<&str>) -> String {
    let label = &change.label;
    match (&*change.on, attribute) {
        ("removal", _) => format!("Paused before {label} is removed"),
        ("attributes", Some(name)) => format!("Paused before `{name}` of {label} changes"),
        _ => format!("Paused before the children of {label} change"),
    }
}

fn label(node: &Tree) -> String {
    let classes = node.classes.iter().take(3).map(|class| format!(".{class}"));
    format!("{}{}", node.tag, classes.collect::<String>())
}

#[cfg(test)]
impl SourcesView {
    pub fn last_element(&self) -> u64 {
        self.elements.last().map_or(0, |stop| stop.id)
    }
}

impl Inspector {
    fn element_stop(&self, node: u32, on: &str) -> Option<&ElementStop> {
        let mut all = self.sources.elements.iter();
        all.find(|stop| stop.node == node && stop.on == on && stop.problem.is_none())
    }
    /// The entries of an element's menu.
    pub fn element_stops(&self, node: &Tree) -> Vec<MenuItem> {
        if !self.debugs() || node.kind != "element" {
            return vec![];
        }
        let parts = PARTS.into_iter();
        let parts = parts.filter(|(on, _)| *on != "removal" || node.tag != "root");
        let items = parts.map(|(on, name)| match self.element_stop(node.id, on) {
            Some(stop) => MenuItem::new(
                Icon::Record,
                format!("Do not break on {name}"),
                Action::Debug(SourceOp::Remove(stop.id)),
            ),
            None => MenuItem::new(
                Icon::Circle,
                format!("Break on {name}"),
                Action::Debug(SourceOp::Element(node.id, on)),
            ),
        });
        items.collect()
    }
    pub(super) fn stop_at_element(&mut self, node: u32, on: &'static str, cx: &mut Context<Self>) {
        let label = self
            .selected_node()
            .filter(|at| at.id == node)
            .map_or(String::new(), label);
        let v = &mut self.sources;
        v.last_id += 1;
        v.elements.push(ElementStop {
            id: v.last_id,
            node,
            selector: None,
            on,
            label,
            active: true,
            gone: false,
            set: None,
            problem: None,
        });
        if v.on {
            self.set_element(self.sources.elements.len() - 1)
        } else {
            self.need_debugger(cx)
        }
    }
    pub(super) fn set_element(&self, i: usize) {
        let stop = &self.sources.elements[i];
        if !stop.active {
            return;
        }
        let mut req = json!({"on": stop.on, "local": stop.id});
        match &stop.selector {
            Some(selector) if stop.node == 0 => {
                req["selector"] = (**selector).into();
                req["wait"] = true.into();
            }
            _ => req["node"] = stop.node.into(),
        }
        self.debug("break", req)
    }
    pub(super) fn unset_element(&self, stop: &ElementStop) {
        if let Some(number) = stop.set {
            self.debug("unbreak", json!({"breakpoint": number}))
        }
    }
    pub(super) fn remove_element(&mut self, id: u64) {
        let all = &mut self.sources.elements;
        if let Some(i) = all.iter().position(|stop| stop.id == id) {
            let old = all.remove(i);
            self.unset_element(&old);
            self.settle();
            self.save_app()
        }
    }
    pub(super) fn turn_element(&mut self, id: u64, on: bool, cx: &mut Context<Self>) {
        let mut all = self.sources.elements.iter();
        let Some(i) = all.position(|stop| stop.id == id) else {
            return;
        };
        let old = self.sources.elements[i].clone();
        self.unset_element(&old);
        self.sources.last_id += 1;
        let stop = &mut self.sources.elements[i];
        if stop.gone {
            stop.unset()
        }
        (stop.id, stop.active, stop.set, stop.problem) = (self.sources.last_id, on, None, None);
        if on && !self.sources.on {
            self.need_debugger(cx)
        } else {
            self.set_element(i)
        }
        self.settle();
        self.save_app()
    }
    /// The answer to one that was set.
    pub(super) fn element_reply(&mut self, req: &Value, result: Result<Value, Failure>) {
        let mut all = self.sources.elements.iter_mut();
        let stop = all.find(|stop| req["local"] == stop.id);
        let set = result.map(serde_json::from_value::<proto::DomBreakpoint>);
        match (stop, set) {
            (Some(stop), Ok(Ok(set))) => {
                stop.set = Some(set.breakpoint);
                stop.found(&set);
                let named = stop.selector != set.selector;
                stop.selector = set.selector;
                if named {
                    self.save_app()
                }
            }
            (None, Ok(Ok(set))) => self.debug("unbreak", json!({"breakpoint": set.breakpoint})),
            (Some(stop), Err(e)) => {
                stop.active = false;
                stop.problem = Some(sentence(&e.message));
                self.settle()
            }
            _ => {}
        }
    }
    /// Turns those off whose element is gone, and tells of those that wait for one.
    pub(super) fn elements_changed(&mut self, now: &[proto::DomBreakpoint]) {
        let mut gone = false;
        for stop in &mut self.sources.elements {
            let Some(now) = now.iter().find(|at| stop.set == Some(at.breakpoint)) else {
                continue;
            };
            stop.found(now);
            if now.note.is_some() && !now.waits {
                (stop.active, stop.gone, stop.set) = (false, true, None);
                gone = true;
            }
        }
        if gone {
            self.settle()
        }
    }
}
