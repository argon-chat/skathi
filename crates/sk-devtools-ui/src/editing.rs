use super::*;

const UNDO_DEPTH: usize = 100;

#[derive(Default)]
pub struct EditState {
    /// Requests that reverse the edits made so far, newest last.
    pub undo: Vec<Value>,
    pub forced: BTreeMap<u32, Vec<String>>,
    /// Classes switched off in the `.cls` bar, kept so they can be switched back on.
    pub off: BTreeMap<u32, Vec<String>>,
    pub hov: bool,
    pub cls: bool,
}

#[derive(Clone, Debug)]
pub enum EditOp {
    Send(Value),
    Undo,
    Force(&'static str),
    Class(String),
    Bar(bool),
    Copy(&'static str),
    Html(u32),
    Owner(u32),
}

pub const FORCEABLE: [&str; 8] = [
    "hover",
    "active",
    "focus",
    "focus-visible",
    "focus-within",
    "visited",
    "checked",
    "disabled",
];

fn checkable(n: &Tree) -> bool {
    n.tag == "option"
        || (n.tag == "input"
            && n.props.get("type").is_some_and(|t| {
                t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio")
            }))
}

fn disableable(n: &Tree) -> bool {
    matches!(
        n.tag.as_str(),
        "button" | "input" | "select" | "textarea" | "fieldset" | "option" | "optgroup"
    )
}

pub fn dom_edit(op: &str, node: u32) -> Value {
    json!({"cmd":"dom-edit","op":op,"node":node})
}

impl Inspector {
    pub fn edit_op(&mut self, op: EditOp, w: &mut Window, cx: &mut Context<Self>) {
        match op {
            EditOp::Send(req) => self.send_tool(req),
            EditOp::Undo => {
                if let Some(mut req) = self.edit.undo.pop() {
                    req["undoing"] = true.into();
                    self.send_tool(req)
                }
            }
            EditOp::Force(state) => {
                let Some(node) = self.style_node() else {
                    return;
                };
                let mut states = self.edit.forced.get(&node).cloned().unwrap_or_default();
                if let Some(i) = states.iter().position(|s| s == state) {
                    states.remove(i);
                } else {
                    states.push(state.to_owned());
                }
                self.send_tool(json!({"cmd":"force-state","node":node,"states":states.join(",")}));
            }
            EditOp::Class(class) => {
                let Some(node) = self.style_node() else {
                    return;
                };
                let Some(n) = self.root().and_then(|r| find(r, node)) else {
                    return;
                };
                let mut on = n.classes.clone();
                let off = self.edit.off.entry(node).or_default();
                if let Some(i) = on.iter().position(|c| *c == class) {
                    on.remove(i);
                    if !off.contains(&class) {
                        off.push(class);
                    }
                } else {
                    off.retain(|c| *c != class);
                    on.push(class);
                }
                let mut req = dom_edit("class", node);
                req["value"] = on.join(" ").into();
                self.send_tool(req)
            }
            EditOp::Bar(cls) => {
                if cls {
                    self.edit.cls = !self.edit.cls;
                    self.edit.hov = false;
                } else {
                    self.edit.hov = !self.edit.hov;
                    self.edit.cls = false;
                }
            }
            EditOp::Copy(what) => {
                let Some(node) = self.selected else { return };
                let mut req = dom_edit(what, node);
                req["purpose"] = "copy".into();
                self.send_tool(req)
            }
            EditOp::Html(node) => {
                let mut req = dom_edit("outer-html", node);
                req["purpose"] = "edit".into();
                self.send_tool(req);
                let mut prompt = dom_edit("html", node);
                prompt["node"] = node.into();
                self.act(Action::Prompt("Edit as HTML", prompt, String::new()), w, cx);
            }
            EditOp::Owner(node) => {
                self.send_tool(json!({"cmd":"components","op":"owner","node":node}));
            }
        }
    }

    /// Fills in a prompt's request from what was typed; `None` when the text says nothing to do.
    pub fn edit_submit(&mut self, mut req: Value, text: String) -> Option<Value> {
        match req["op"].as_str().unwrap_or_default() {
            "add-attr" => {
                let text = text.trim();
                let (name, value) = match text.split_once('=') {
                    Some((n, v)) => (n.trim(), v.trim().trim_matches(['"', '\''])),
                    None => (text, ""),
                };
                if name.is_empty() {
                    return None;
                }
                req["op"] = "attr".into();
                req["name"] = name.into();
                req["value"] = value.into();
            }
            "add-class" => {
                let node = req["node"].as_u64()? as u32;
                let n = self.root().and_then(|r| find(r, node))?;
                let mut classes = n.classes.clone();
                for c in text.split_whitespace() {
                    if !classes.iter().any(|x| x == c) {
                        classes.push(c.to_owned());
                    }
                }
                req["op"] = "class".into();
                req["value"] = classes.join(" ").into();
            }
            "rename-attr" => {
                let to = text.trim();
                if to.is_empty() {
                    req["op"] = "remove-attr".into();
                } else {
                    req["to"] = to.into();
                }
            }
            "attr" if req["name"] == "class" => {
                req["op"] = "class".into();
                req["value"] = text.into();
            }
            _ => req["value"] = text.into(),
        }
        Some(req)
    }

    pub fn dom_edit_reply(&mut self, req: &Value, data: &Value, cx: &mut Context<Self>) {
        match req["purpose"].as_str() {
            Some("copy") => {
                if let Some(text) = data["text"].as_str() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                }
                return;
            }
            Some("edit") => {
                if let Some(text) = data["text"].as_str()
                    && self.menu == Some(Menu::Value)
                {
                    self.writes += 1;
                    let writes = self.writes;
                    self.field.update(cx, |f, cx| {
                        f.sync_value(text, writes, cx);
                        f.select_all_text(cx)
                    });
                }
                return;
            }
            _ => {}
        }
        if req["undoing"] != true
            && let Some(undo) = data.get("undo").filter(|u| u.is_object())
        {
            self.edit.undo.push(undo.clone());
            if self.edit.undo.len() > UNDO_DEPTH {
                self.edit.undo.remove(0);
            }
        }
        if matches!(req["op"].as_str(), Some("duplicate" | "html"))
            && let Some(node) = data["node"].as_u64()
        {
            self.pending = Some(node as u32);
        }
        self.details();
    }

    pub fn forced_reply(&mut self, data: &Value) {
        if let Some(node) = data["node"].as_u64() {
            let states: Vec<String> =
                serde_json::from_value(data["states"].clone()).unwrap_or_default();
            if states.is_empty() {
                self.edit.forced.remove(&(node as u32));
            } else {
                self.edit.forced.insert(node as u32, states);
            }
        }
        self.details();
    }

    pub fn forced_here(&self) -> &[String] {
        self.style_node()
            .and_then(|n| self.edit.forced.get(&n))
            .map_or(&[], Vec::as_slice)
    }

    /// The `:hov` and `.cls` bars under the Styles filter.
    pub fn edit_bars(&self, cx: &Context<Self>) -> Option<Div> {
        let t = self.theme;
        let node = self.style_node()?;
        let n = self
            .root()
            .and_then(|r| find(r, node))
            .filter(|n| n.kind == "element")?;
        if self.edit.hov {
            let forced = self.forced_here();
            let states = FORCEABLE.iter().filter(|s| match **s {
                "checked" => checkable(n),
                "disabled" => disableable(n),
                _ => true,
            });
            return Some(
                column()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(t.subtle)
                            .child("Force element state"),
                    )
                    .child(row().flex_wrap().gap_1().children(states.map(|s| {
                        if *s == "visited" {
                            return self
                                .tip(
                                    self.chip(":visited", false, Action::Escape, cx)
                                        .opacity(0.45),
                                    "Skathi keeps no visited links, so :visited rules never apply",
                                )
                                .into_any_element();
                        }
                        let on = forced.iter().any(|f| f == s);
                        self.chip(&format!(":{s}"), on, Action::Editing(EditOp::Force(s)), cx)
                            .into_any_element()
                    }))),
            );
        }
        if self.edit.cls {
            let off = self.edit.off.get(&node).cloned().unwrap_or_default();
            let mut all: Vec<(String, bool)> =
                n.classes.iter().map(|c| (c.clone(), true)).collect();
            all.extend(
                off.into_iter()
                    .filter(|c| !n.classes.contains(c))
                    .map(|c| (c, false)),
            );
            let mut add = dom_edit("add-class", node);
            add["node"] = node.into();
            return Some(
                column()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(t.subtle)
                            .child("Classes"),
                    )
                    .child(
                        row()
                            .flex_wrap()
                            .gap_1()
                            .children(all.into_iter().map(|(c, on)| {
                                self.chip(
                                    &format!(".{c}"),
                                    on,
                                    Action::Editing(EditOp::Class(c.clone())),
                                    cx,
                                )
                            }))
                            .child(
                                self.tip(
                                    self.icon_button(
                                        Icon::Plus,
                                        "Add class",
                                        Action::Prompt("Add classes", add, String::new()),
                                        cx,
                                    )
                                    .size(px(20.)),
                                    "Add class",
                                ),
                            ),
                    ),
            );
        }
        None
    }

    /// Items of the Elements context menu for the selected node.
    pub fn context_items(&self) -> Vec<(String, Action)> {
        let mut items = Vec::new();
        let Some(node) = self.selected_node() else {
            return items;
        };
        let id = node.id;
        let item = |label: &str, action: Action| (label.to_owned(), action);
        if node.kind == "text" {
            items.push(item(
                "Edit text",
                Action::Prompt("Edit text", dom_edit("text", id), node.text.clone()),
            ));
        }
        if node.kind == "element" {
            items.push(item("Edit as HTML", Action::Editing(EditOp::Html(id))));
            items.push(item(
                "Add attribute",
                Action::Prompt(
                    "Add attribute · name=\"value\"",
                    dom_edit("add-attr", id),
                    String::new(),
                ),
            ));
            items.push(item(
                "Duplicate element",
                Action::Editing(EditOp::Send(dom_edit("duplicate", id))),
            ));
        }
        items.push(item(
            "Delete element",
            Action::Editing(EditOp::Send(dom_edit("delete", id))),
        ));
        if node.kind == "element" {
            items.push(item(
                "Copy selector",
                Action::Editing(EditOp::Copy("selector")),
            ));
        }
        items.push(item(
            "Copy outerHTML",
            Action::Editing(EditOp::Copy("outer-html")),
        ));
        items.push(item("Copy path", Action::CopyPath));
        if node.kind == "element" {
            items.push(item("Reveal component", Action::Editing(EditOp::Owner(id))));
            items.push(item("Scroll into view", Action::ScrollIntoView));
            items.push(item("Add declaration", Action::Edit(String::new())));
        }
        items.push(item("Refresh", Action::Refresh));
        if node.kind == "element" && node.tag == "root" {
            items.retain(|(l, _)| {
                !matches!(
                    l.as_str(),
                    "Delete element" | "Duplicate element" | "Edit as HTML"
                )
            });
        }
        items
    }

    pub fn edit_state(&self) -> Value {
        json!({
            "undo": self.edit.undo.len(), "forced": self.edit.forced, "hov": self.edit.hov, "cls": self.edit.cls,
            "context": self.context_items().into_iter().map(|(l, _)| l).collect::<Vec<_>>(),
        })
    }
}
