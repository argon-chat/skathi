use super::*;
use crate::model::label;
fn flatten<'a>(
    node: &'a Tree,
    depth: usize,
    expanded: Option<&HashSet<u32>>,
    rows: &mut Vec<(&'a Tree, usize)>,
) {
    rows.push((node, depth));
    if expanded.is_none_or(|e| e.contains(&node.id)) {
        for child in node.children.iter().flatten() {
            flatten(child, depth + 1, expanded, rows)
        }
    }
}
impl Inspector {
    pub fn rows(&self) -> Vec<(&Tree, usize)> {
        let mut rows = vec![];
        if let Some(root) = self.root() {
            flatten(root, 0, Some(&self.expanded), &mut rows)
        }
        rows
    }
    pub fn all_rows(&self) -> Vec<(&Tree, usize)> {
        let mut rows = vec![];
        if let Some(root) = self.root() {
            flatten(root, 0, None, &mut rows)
        }
        rows
    }
    pub fn tree(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let tree = div()
            .id("tree-items")
            .role(Role::Tree)
            .font_family(t.mono)
            .children(self.rows().into_iter().map(|(n, depth)| {
                let id = n.id;
                let open = self.expanded.contains(&id);
                let branch = n.truncated.is_some() || !n.children.is_empty();
                let selected = self.selected == Some(id);
                let text = n
                    .text
                    .trim()
                    .chars()
                    .take(180)
                    .collect::<String>()
                    .replace('\n', " ");
                row()
                    .id(("node", id))
                    .h(t.row)
                    .pl(px(4. + depth as f32 * 14.))
                    .cursor_pointer()
                    .role(Role::TreeItem)
                    .aria_label(label(n))
                    .aria_selected(selected)
                    .tab_index(if selected { 0 } else { -1 })
                    .when(branch, |b| b.aria_expanded(open))
                    .when(selected, |b| b.bg(t.selection))
                    .hover(move |b| b.bg(t.selection))
                    .on_hover(cx.listener(move |v, over: &bool, _, _| {
                        if !v.picking {
                            v.client.request(
                            json!({"cmd":"highlight","window":v.window,"node":id,"clear":!*over}),
                        )
                        }
                    }))
                    .on_click(cx.listener(move |v, _, w, cx| v.act(Action::Select(id), w, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, _, w, cx| {
                            v.select(id);
                            v.act(Action::Menu(Menu::Context), w, cx)
                        }),
                    )
                    .child(if branch {
                        self.button(if open { "▾" } else { "▸" }, Action::Expand(id), cx)
                            .aria_label(if open { "Collapse" } else { "Expand" })
                            .w(px(17.))
                            .px_0()
                            .text_color(t.muted)
                            .into_any_element()
                    } else {
                        div().w(px(17.)).into_any_element()
                    })
                    .child(div().text_color(t.tag).child(if n.tag.is_empty() {
                        n.kind.clone()
                    } else {
                        format!("<{}", n.tag)
                    }))
                    .children(
                        n.props
                            .iter()
                            .filter(|(k, _)| k.as_str() != "class" || n.classes.is_empty())
                            .map(|(k, v)| (k.as_str(), v.clone()))
                            .chain((!n.classes.is_empty()).then(|| ("class", n.classes.join(" "))))
                            .map(|(name, value)| {
                                row()
                                    .ml_1()
                                    .child(div().text_color(t.accent).child(format!("{name}=")))
                                    .child(
                                        div()
                                            .text_color(t.value)
                                            .child(format!("\"{}\"", value.replace('"', "&quot;"))),
                                    )
                            }),
                    )
                    .when(!n.tag.is_empty(), |r| {
                        r.child(div().text_color(t.tag).child(">"))
                    })
                    .when(!text.is_empty(), |r| {
                        r.child(div().ml_2().text_color(t.value).child(format!("“{text}”")))
                    })
                    .when_some(n.truncated, |r, count| {
                        r.child(div().ml_2().text_color(t.muted).child(format!("… {count}")))
                    })
            }));
        let crumbs = row()
            .h(t.row + px(4.))
            .border_t_1()
            .border_color(t.border)
            .bg(t.bar)
            .id("breadcrumbs")
            .overflow_x_scroll()
            .children(self.path().into_iter().filter_map(|id| {
                Some(self.button(
                    format!("› {}  #{id}", label(find(self.root()?, id)?)),
                    Action::Select(id),
                    cx,
                ))
            }));
        fill()
            .child(self.scroll("tree", &self.tree_scroll, tree))
            .child(crumbs)
    }
}
