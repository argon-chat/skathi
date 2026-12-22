use super::*;
use gpui::AnyElement;
use sk_devtools_proto::components::{
    Component, Components, Detail, Section, Stores, Value as Shown,
};

pub const COMPONENTS: usize = 6;

#[derive(Default)]
pub struct ComponentsView {
    pub tree: Option<Components>,
    pub selected: Option<u64>,
    pub detail: Option<Detail>,
    pub stores: Option<Stores>,
    /// The Pinia view instead of the component view, with the store it shows.
    pub pinia: bool,
    pub store: Option<String>,
    pub collapsed: HashSet<u64>,
    /// Expanded values, as `section/key/key…` paths.
    pub open: HashSet<String>,
    pub needle: String,
    /// A refresh is owed; the next request goes out when the previous one answered.
    pub stale: bool,
    pub waiting: bool,
}

#[derive(Clone, Debug)]
pub enum CompOp {
    Select(u64),
    Fold(u64),
    Open(String),
    View(bool),
    Store(String),
    RevealElement(u32),
    Edit {
        section: String,
        path: Vec<String>,
        value: String,
    },
}

fn depth_of(tree: &Components, c: &Component) -> usize {
    let mut depth = 0;
    let mut parent = c.parent;
    while let Some(p) = parent {
        depth += 1;
        parent = tree
            .components
            .iter()
            .find(|x| x.id == p)
            .and_then(|x| x.parent);
        if depth > 256 {
            break;
        }
    }
    depth
}

/// Components in tree order: each after its parent, children in the order the walk found them.
fn ordered(tree: &Components) -> Vec<&Component> {
    let mut out = Vec::with_capacity(tree.components.len());
    let ids: HashSet<u64> = tree.components.iter().map(|c| c.id).collect();
    let mut stack: Vec<&Component> = tree
        .components
        .iter()
        .filter(|c| c.parent.is_none_or(|p| !ids.contains(&p)))
        .rev()
        .collect();
    while let Some(c) = stack.pop() {
        out.push(c);
        stack.extend(
            tree.components
                .iter()
                .filter(|k| k.parent == Some(c.id))
                .rev(),
        );
    }
    out
}

fn literal(value: &Shown) -> String {
    match value.kind.as_str() {
        "undefined" => "null".into(),
        _ => value.preview.clone(),
    }
}

impl Inspector {
    pub fn components_request(&mut self, op: &str, extra: Value) {
        let mut req = json!({"cmd":"components","op":op});
        if let (Value::Object(r), Value::Object(e)) = (&mut req, extra) {
            r.extend(e);
        }
        self.send_tool(req)
    }

    /// Asks for the tree and what the panel shows, at most one round in flight.
    pub fn components_refresh(&mut self) {
        if self.comps.waiting {
            self.comps.stale = true;
            return;
        }
        self.comps.waiting = true;
        self.comps.stale = false;
        self.components_request("tree", json!({}));
        if self.comps.pinia {
            self.components_request("stores", json!({}));
        } else if let Some(id) = self.comps.selected {
            self.components_request("detail", json!({"component":id}));
        }
    }

    pub fn components_reply(&mut self, req: &Value, data: Value) {
        match req["op"].as_str().unwrap_or("tree") {
            "tree" => {
                self.comps.waiting = false;
                self.comps.tree = serde_json::from_value(data).ok();
                let ids: HashSet<u64> = self
                    .comps
                    .tree
                    .iter()
                    .flat_map(|t| t.components.iter().map(|c| c.id))
                    .collect();
                if self.comps.selected.is_none_or(|id| !ids.contains(&id)) {
                    self.comps.selected = self
                        .comps
                        .tree
                        .as_ref()
                        .and_then(|t| ordered(t).first().map(|c| c.id));
                    self.comps.detail = None;
                    if let Some(id) = self.comps.selected
                        && !self.comps.pinia
                    {
                        self.components_request("detail", json!({"component":id}));
                    }
                }
                if self.comps.stale {
                    self.components_refresh();
                }
            }
            "detail" if req["component"].as_u64() == self.comps.selected => {
                self.comps.detail = serde_json::from_value(data).ok();
            }
            "stores" => {
                self.comps.stores = serde_json::from_value(data).ok();
                if self.comps.store.is_none() {
                    self.comps.store = self
                        .comps
                        .stores
                        .as_ref()
                        .and_then(|s| s.stores.first().map(|s| s.id.clone()));
                }
            }
            "owner" => {
                if let Some(id) = data["component"].as_u64() {
                    self.panel = COMPONENTS;
                    self.comps.pinia = false;
                    self.comps.selected = Some(id);
                    self.comps.detail = None;
                    self.components_refresh();
                } else {
                    self.errors[0] = Some("No component rendered this element.".into());
                }
            }
            "edit" | "store-edit" => self.components_refresh(),
            _ => {}
        }
    }

    pub fn comp_op(&mut self, op: CompOp) {
        match op {
            CompOp::Select(id) => {
                self.comps.selected = Some(id);
                self.comps.detail = None;
                self.comps.pinia = false;
                self.components_request("detail", json!({"component":id}));
                if let Some(root) = self.component_roots(id).first() {
                    self.client.request(
                        json!({"cmd":"highlight","window":self.window,"node":root,"ms":1200}),
                    );
                }
            }
            CompOp::Fold(id) => {
                if !self.comps.collapsed.remove(&id) {
                    self.comps.collapsed.insert(id);
                }
            }
            CompOp::Open(path) => {
                if !self.comps.open.remove(&path) {
                    self.comps.open.insert(path);
                }
            }
            CompOp::View(pinia) => {
                self.comps.pinia = pinia;
                self.components_refresh();
            }
            CompOp::Store(id) => {
                self.comps.pinia = true;
                self.comps.store = Some(id);
                self.components_refresh();
            }
            CompOp::RevealElement(node) => {
                self.panel = 0;
                self.select(node);
            }
            CompOp::Edit {
                section,
                path,
                value,
            } => {
                if self.comps.pinia {
                    let store = self.comps.store.clone().unwrap_or_default();
                    self.components_request(
                        "store-edit",
                        json!({"store":store,"section":section,"path":serde_json::to_string(&path).unwrap_or_default(),"value":value}),
                    );
                } else if let Some(id) = self.comps.selected {
                    self.components_request(
                        "edit",
                        json!({"component":id,"section":section,"path":serde_json::to_string(&path).unwrap_or_default(),"value":value}),
                    );
                }
            }
        }
    }

    pub fn component_roots(&self, id: u64) -> Vec<u32> {
        self.comps
            .tree
            .iter()
            .flat_map(|t| &t.components)
            .find(|c| c.id == id)
            .map(|c| c.roots.clone())
            .unwrap_or_default()
    }

    pub fn components_state(&self) -> Value {
        let detail = self.comps.detail.as_ref().map(|d| {
            json!({
                "id": d.id, "name": d.name, "framework": d.framework, "file": d.file,
                "stores": d.stores, "notes": d.notes.len(),
                "events": d.events.iter().map(|e| &e.event).collect::<Vec<_>>(),
                "sections": d.sections.iter().map(|s| json!({
                    "id": s.id,
                    "values": s.entries.iter().map(|e| (e.key.clone(), e.value.preview.clone())).collect::<BTreeMap<_, _>>(),
                })).collect::<Vec<_>>(),
            })
        });
        let stores = self.comps.stores.as_ref().map(|s| {
            s.stores
                .iter()
                .map(|store| {
                    let values: BTreeMap<String, String> = store
                        .sections
                        .iter()
                        .flat_map(|sec| {
                            sec.entries.iter().map(move |e| {
                                (format!("{}.{}", sec.id, e.key), e.value.preview.clone())
                            })
                        })
                        .collect();
                    (store.id.clone(), values)
                })
                .collect::<BTreeMap<_, _>>()
        });
        json!({
            "framework": self.comps.tree.as_ref().and_then(|t| t.framework.clone()),
            "names": self.comps.tree.iter().flat_map(|t| ordered(t)).map(|c| (c.id, c.name.clone(), c.roots.clone())).collect::<Vec<_>>(),
            "selected": self.comps.selected, "pinia": self.comps.pinia, "store": self.comps.store,
            "detail": detail, "stores": stores,
        })
    }

    fn value_rows(
        &self,
        section: &str,
        editable: bool,
        path: Vec<String>,
        value: &Shown,
        rows: &mut Vec<AnyElement>,
        cx: &Context<Self>,
    ) {
        let t = self.theme;
        let key = path.last().cloned().unwrap_or_default();
        let depth = path.len().saturating_sub(1);
        let id = format!("{section}/{}", path.join("/"));
        let branch = value.entries.as_ref().is_some_and(|e| !e.is_empty()) || value.truncated;
        let open = self.comps.open.contains(&id);
        let color = match value.kind.as_str() {
            "string" => t.string,
            "number" | "bigint" => t.number,
            "boolean" | "null" | "undefined" => t.keyword,
            "function" => t.subtle,
            _ => t.text,
        };
        let edit = editable && value.editable;
        let mut line = row()
            .id(SharedString::from(format!("val-{id}")))
            .h(px(22.))
            .pl(px(8. + depth as f32 * 14.))
            .pr_2()
            .gap_1()
            .font_family(t.mono)
            .text_size(px(12.))
            .hover(move |s| s.bg(t.hover))
            .child(if branch {
                self.clickable(
                    SharedString::from(format!("open-{id}")),
                    Action::Comp(CompOp::Open(id.clone())),
                    cx,
                )
                .aria_label(if open { "Collapse" } else { "Expand" })
                .size(px(14.))
                .flex_none()
                .justify_center()
                .border_0()
                .text_color(t.subtle)
                .child(
                    icon(if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    })
                    .size(px(12.)),
                )
                .into_any_element()
            } else {
                div().w(px(14.)).flex_none().into_any_element()
            })
            .child(
                div()
                    .flex_none()
                    .text_color(t.property)
                    .child(self.selectable(key.clone())),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(t.subtle)
                    .child(self.selectable(": ")),
            );
        let shown = match (value.kind.as_str(), value.size) {
            ("array" | "map" | "set" | "object", Some(n)) if value.preview == "{…}" => {
                format!("{{…}} {n} keys")
            }
            _ => value.preview.clone(),
        };
        if edit && value.kind == "boolean" {
            let flipped = if value.preview == "true" {
                "false"
            } else {
                "true"
            };
            line = line.child(
                self.tip(
                    self.clickable(
                        SharedString::from(format!("flip-{id}")),
                        Action::Comp(CompOp::Edit {
                            section: section.to_owned(),
                            path: path.clone(),
                            value: flipped.to_owned(),
                        }),
                        cx,
                    )
                    .aria_label(SharedString::from(format!("Set {key} to {flipped}")))
                    .px_1()
                    .text_color(color)
                    .hover(move |s| s.bg(t.selection))
                    .child(shown),
                    "Click to toggle",
                ),
            );
        } else if edit {
            line = line.child(
                self.tip(
                    self.clickable(
                        SharedString::from(format!("edit-{id}")),
                        Action::Prompt(
                            "Edit value · a JSON literal",
                            json!({"cmd":"components","op":"edit-value","section":section,"path":path}),
                            literal(value),
                        ),
                        cx,
                    )
                    .aria_label(SharedString::from(format!("Edit {key}")))
                    .min_w_0()
                    .px_1()
                    .text_color(color)
                    .hover(move |s| s.bg(t.selection))
                    .child(div().truncate().child(shown))
                    .child(icon(Icon::Pencil).size(px(12.)).text_color(t.subtle).ml_1()),
                    "Click to edit",
                ),
            );
        } else {
            line = line.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .child(self.selectable(shown)),
            );
        }
        rows.push(line.into_any_element());
        if !open {
            return;
        }
        for entry in value.entries.iter().flatten() {
            let mut sub = path.clone();
            sub.push(entry.key.clone());
            self.value_rows(section, editable, sub, &entry.value, rows, cx);
        }
        if value.truncated {
            rows.push(
                div()
                    .pl(px(36. + depth as f32 * 14.))
                    .h(px(22.))
                    .text_color(t.subtle)
                    .child(if value.entries.is_none() {
                        "Nested deeper than the inspector reads"
                    } else {
                        "More entries than the inspector lists"
                    })
                    .into_any_element(),
            );
        }
    }

    fn section_block(&self, section: &Section, cx: &Context<Self>) -> Div {
        let mut rows = Vec::new();
        for entry in &section.entries {
            self.value_rows(
                &section.id,
                section.editable,
                vec![entry.key.clone()],
                &entry.value,
                &mut rows,
                cx,
            );
        }
        column()
            .child(self.heading(format!("{} · {}", section.title, section.entries.len())))
            .child(column().py_1().children(rows))
    }

    fn component_tree(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let needle = self.comps.needle.to_lowercase();
        let Some(tree) = &self.comps.tree else {
            return column().flex_1();
        };
        let ordered = ordered(tree);
        let hidden: HashSet<u64> = {
            let mut hidden = HashSet::new();
            for c in &ordered {
                if c.parent
                    .is_some_and(|p| hidden.contains(&p) || self.comps.collapsed.contains(&p))
                {
                    hidden.insert(c.id);
                }
            }
            hidden
        };
        let rows = ordered
            .iter()
            .filter(|c| {
                if needle.is_empty() {
                    !hidden.contains(&c.id)
                } else {
                    c.name.to_lowercase().contains(&needle)
                }
            })
            .map(|c| {
                let id = c.id;
                let depth = if needle.is_empty() { depth_of(tree, c) } else { 0 };
                let selected = self.comps.selected == Some(id) && !self.comps.pinia;
                let branch = tree.components.iter().any(|k| k.parent == Some(id));
                let open = !self.comps.collapsed.contains(&id);
                let roots = c.roots.clone();
                row()
                    .id(("component", id as u32))
                    .h(px(22.))
                    .pl(px(6. + depth as f32 * 14.))
                    .pr_3()
                    .gap_1()
                    .cursor_pointer()
                    .role(Role::TreeItem)
                    .aria_label(SharedString::from(c.name.clone()))
                    .aria_selected(selected)
                    .when(!selected, |b| b.hover(move |b| b.bg(t.hover)))
                    .when(selected, |b| b.bg(t.selected))
                    .on_hover(cx.listener(move |v, over: &bool, _, _| {
                        if let Some(root) = roots.first() {
                            v.client.request(
                                json!({"cmd":"highlight","window":v.window,"node":root,"clear":!*over}),
                            )
                        }
                    }))
                    .on_click(cx.listener(move |v, _, w, cx| {
                        v.act(Action::Comp(CompOp::Select(id)), w, cx)
                    }))
                    .child(if branch && needle.is_empty() {
                        self.clickable(
                            SharedString::from(format!("fold-{id}")),
                            Action::Comp(CompOp::Fold(id)),
                            cx,
                        )
                        .aria_label(if open { "Collapse" } else { "Expand" })
                        .size(px(14.))
                        .flex_none()
                        .justify_center()
                        .border_0()
                        .text_color(t.subtle)
                        .child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }).size(px(12.)))
                        .into_any_element()
                    } else {
                        div().w(px(14.)).flex_none().into_any_element()
                    })
                    .child(
                        row()
                            .child(div().text_color(t.subtle).child("<"))
                            .child(div().text_color(t.tag).child(c.name.clone()))
                            .child(div().text_color(t.subtle).child(">")),
                    )
                    .when(c.roots.is_empty(), |r| {
                        r.child(div().ml_2().text_size(px(11.)).text_color(t.subtle).child("no elements"))
                    })
            })
            .collect::<Vec<_>>();
        let empty = rows.is_empty();
        let list = div()
            .py_1()
            .font_family(t.mono)
            .text_size(px(12.))
            .children(rows);
        fill()
            .child(self.scroll("components", list).role(Role::Tree))
            .when(empty && !needle.is_empty(), |c| {
                c.child(self.note("No component matches the filter."))
            })
    }

    fn component_detail(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let Some(d) = &self.comps.detail else {
            return column()
                .flex_1()
                .child(self.note("Select a component to see its props and state."));
        };
        let roots = self.component_roots(d.id);
        let source = d.file.as_ref().map(|f| {
            let name = f.rsplit(['/', '\\']).next().unwrap_or(f);
            match d.line {
                Some(line) => (format!("{name}:{line}"), format!("{f}:{line}")),
                None => (name.to_owned(), f.clone()),
            }
        });
        let mut body = column();
        for note in &d.notes {
            body = body.child(
                row()
                    .px_3()
                    .py_1()
                    .gap_2()
                    .items_start()
                    .border_b_1()
                    .border_color(t.border)
                    .text_color(t.muted)
                    .child(
                        icon(Icon::Info)
                            .size(px(14.))
                            .mt(px(2.))
                            .text_color(t.subtle),
                    )
                    .child(div().flex_1().child(self.selectable(note.clone()))),
            );
        }
        for section in &d.sections {
            body = body.child(self.section_block(section, cx));
        }
        if d.sections.is_empty() {
            body = body.child(self.note("This component has no props or state."));
        }
        if !d.stores.is_empty() {
            body =
                body.child(self.heading(format!("Pinia stores · {}", d.stores.len())))
                    .child(row().px_3().py_2().gap_1().flex_wrap().children(
                        d.stores.iter().map(|s| {
                            self.chip(s, false, Action::Comp(CompOp::Store(s.clone())), cx)
                        }),
                    ));
        }
        if d.framework == "vue" {
            body = body.child(self.heading(format!("Emitted events · {}", d.events.len())));
            if d.events.is_empty() {
                body = body.child(self.note("No events emitted since the inspector attached."));
            }
            for e in d.events.iter().rev() {
                body = body.child(
                    row()
                        .h(px(22.))
                        .px_3()
                        .gap_2()
                        .font_family(t.mono)
                        .text_size(px(12.))
                        .child(
                            div()
                                .w(px(64.))
                                .flex_none()
                                .text_color(t.subtle)
                                .child(self.selectable(format!("{:.1} s", e.at / 1000.))),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(t.property)
                                .child(self.selectable(e.event.clone())),
                        )
                        .child(
                            div().min_w_0().truncate().text_color(t.text).child(
                                self.selectable(
                                    e.args
                                        .iter()
                                        .map(|a| a.preview.clone())
                                        .collect::<Vec<_>>()
                                        .join(", "),
                                ),
                            ),
                        ),
                );
            }
        }
        column()
            .flex_1()
            .min_h_0()
            .child(
                self.toolbar()
                    .child(
                        div()
                            .pl_1()
                            .font_family(t.mono)
                            .text_color(t.tag)
                            .child(format!("<{}>", d.name)),
                    )
                    .when_some(source, |r, (name, path)| {
                        r.child(
                            self.tip(
                                div()
                                    .id("component-source")
                                    .min_w_0()
                                    .truncate()
                                    .text_color(t.subtle)
                                    .child(name),
                                path,
                            ),
                        )
                    })
                    .child(div().flex_1())
                    .when_some(roots.first().copied(), |r, root| {
                        r.child(self.tip(
                            self.labeled(
                                Icon::Inspect,
                                "Reveal in Elements",
                                Action::Comp(CompOp::RevealElement(root)),
                                cx,
                            ),
                            "Select its first root element in Elements",
                        ))
                    }),
            )
            .child(self.scroll_item("component-detail", &d.id.to_string(), body))
    }

    fn store_view(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let Some(stores) = &self.comps.stores else {
            return column().flex_1();
        };
        if stores.stores.is_empty() {
            return self.empty(
                Icon::Database,
                if stores.pinia {
                    "No stores yet"
                } else {
                    "Pinia is not installed"
                },
                if stores.pinia {
                    "A store appears here once a component first uses it."
                } else {
                    "The app installs no Pinia instance, so there are no stores to show."
                },
            );
        }
        let list = column()
            .w(px(200.))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(t.border)
            .py_1()
            .children(stores.stores.iter().map(|s| {
                let current = self.comps.store.as_deref() == Some(s.id.as_str());
                self.clickable(
                    SharedString::from(format!("store-{}", s.id)),
                    Action::Comp(CompOp::Store(s.id.clone())),
                    cx,
                )
                .aria_label(SharedString::from(s.id.clone()))
                .h(px(24.))
                .mx_1()
                .px_2()
                .gap_2()
                .font_family(t.mono)
                .when(current, |b| b.bg(t.selected))
                .when(!current, |b| b.hover(move |s| s.bg(t.hover)))
                .child(icon(Icon::Database).size(px(14.)).text_color(t.muted))
                .child(div().truncate().child(s.id.clone()))
            }));
        let store = stores
            .stores
            .iter()
            .find(|s| self.comps.store.as_deref() == Some(s.id.as_str()));
        let mut body = column();
        for section in store.iter().flat_map(|s| &s.sections) {
            body = body.child(self.section_block(section, cx));
        }
        row()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .child(list)
            .child(self.scroll_item(
                "store-detail",
                self.comps.store.as_deref().unwrap_or_default(),
                body,
            ))
    }

    pub fn components_panel(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let framework = self.comps.tree.as_ref().and_then(|t| t.framework.clone());
        let pinia = self.comps.tree.as_ref().is_some_and(|t| t.pinia);
        let bar = self
            .toolbar()
            .child(self.chip(
                "Components",
                !self.comps.pinia,
                Action::Comp(CompOp::View(false)),
                cx,
            ))
            .when(pinia, |r| {
                r.child(self.chip(
                    "Pinia",
                    self.comps.pinia,
                    Action::Comp(CompOp::View(true)),
                    cx,
                ))
            })
            .child(self.divider())
            .when(!self.comps.pinia, |r| r.child(self.component_filter(cx)))
            .when(self.comps.pinia, |r| r.child(div().flex_1()))
            .when_some(framework.clone(), |r, f| {
                r.child(self.badge(if f == "vue" { "Vue" } else { "Svelte" }, t.accent))
            })
            .child(self.tip(
                self.icon_button(
                    Icon::Refresh,
                    "Refresh components",
                    Action::Comp(CompOp::View(self.comps.pinia)),
                    cx,
                ),
                "Refresh",
            ));
        let main = match (&self.comps.tree, framework) {
            (None, _) => self.empty(Icon::Cube, "Reading components…", "The app's component tree loads in a moment."),
            (Some(_), None) => self.empty(
                Icon::Cube,
                "No components",
                "No Vue or Svelte app is mounted in this window, or it was built for production, where components keep no debug information.",
            ),
            _ if self.comps.pinia => self.store_view(cx),
            _ => row()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(self.component_tree(cx))
                .child(self.splitter(cx))
                .child(
                    column()
                        .w(relative(self.split))
                        .min_w(px(260.))
                        .h_full()
                        .flex_shrink_0()
                        .child(self.component_detail(cx)),
                ),
        };
        fill().child(bar).child(main)
    }

    fn component_filter(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let view = cx.weak_entity();
        row()
            .flex_1()
            .min_w_0()
            .h(px(24.))
            .px_2()
            .gap_1p5()
            .rounded(px(4.))
            .bg(t.sunken)
            .border_1()
            .border_color(t.border)
            .child(icon(Icon::Filter).size(px(14.)).text_color(t.subtle))
            .child(div().flex_1().min_w_0().child(sk_elements::text_input(
                &self.comp_field,
                sk_elements::TextInputOptions {
                    font_size: px(12.),
                    tab_index: Some(0),
                    placeholder: "Filter components".into(),
                    text_color: t.text,
                    placeholder_color: t.subtle,
                    caret_color: t.accent,
                    selection_color: t.selected,
                    ..Default::default()
                },
                sk_elements::TextInputHandlers::with_change(std::rc::Rc::new(
                    move |text, _, _, cx| {
                        let _ = view.update(cx, |v, cx| {
                            v.comps.needle = text.trim().to_owned();
                            cx.notify()
                        });
                    },
                )),
                cx,
            )))
    }
}
