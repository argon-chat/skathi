use super::*;
use crate::model::label;

const INDENT: f32 = 14.;
const INLINE_TEXT: usize = 80;
pub const TREE: &str = "tree";

fn blank(n: &Tree) -> bool {
    n.kind == "text" && n.text.trim().is_empty()
}
/// Vue's anchors and whitespace-only text: hidden unless the setting shows them.
fn internal(n: &Tree) -> bool {
    n.kind == "anchor" || blank(n)
}
fn shown(n: &Tree, all: bool) -> impl Iterator<Item = &Tree> {
    n.children
        .iter()
        .flatten()
        .filter(move |c| all || !internal(c))
}
/// An element whose only child is a short line of text shows it on its own row.
pub fn inline_text(n: &Tree, all: bool) -> Option<String> {
    if n.kind != "element" || n.truncated.is_some() {
        return None;
    }
    let text = if n.text.is_empty() {
        let mut kids = shown(n, all);
        let only = kids.next().filter(|c| c.kind == "text")?;
        if kids.next().is_some() {
            return None;
        }
        only.text.trim()
    } else {
        n.text.trim()
    };
    (!text.is_empty() && text.chars().count() <= INLINE_TEXT && !text.contains('\n'))
        .then(|| text.to_owned())
}
fn clip(text: &str) -> String {
    text.trim()
        .chars()
        .take(180)
        .collect::<String>()
        .replace('\n', " ")
}

fn tree_view(v: &Inspector, cx: &Context<Inspector>) -> Div {
    let t = v.theme;
    let path: HashSet<u32> = v.path().into_iter().collect();
    let rows = v.rows();
    let all = v.settings.internal;
    let tree = div()
        .py_1()
        .font_family(t.mono)
        .text_size(px(12.))
        .children(rows.into_iter().map(|(n, depth)| {
            let id = n.id;
            let open = v.expanded.contains(&id);
            let inline = inline_text(n, all);
            let branch =
                n.truncated.is_some() || (inline.is_none() && shown(n, all).next().is_some());
            let selected = v.selected == Some(id);
            let comment = match n.kind.as_str() {
                "anchor" if n.text.is_empty() => Some("<!---->".to_owned()),
                "anchor" => Some(format!("<!-- {} -->", n.text)),
                "text" if n.text.is_empty() => Some("<!-- empty text -->".to_owned()),
                "text" if blank(n) => Some("<!-- whitespace -->".to_owned()),
                _ => None,
            };
            let quoted = (n.kind == "text" && comment.is_none()).then(|| clip(&n.text));
            let mut line = row()
                .id(("node", id))
                .relative()
                .h(px(20.))
                .pl(px(6. + depth as f32 * INDENT))
                .pr_3()
                .cursor_pointer()
                .role(Role::TreeItem)
                .aria_label(label(n))
                .aria_selected(selected)
                .tab_index(if selected { 0 } else { -1 })
                .when(branch, |b| b.aria_expanded(open))
                .when(!selected, |b| b.hover(move |b| b.bg(t.hover)))
                .when(selected, |b| b.bg(t.selected))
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
                    cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                        v.select(id);
                        v.anchor = (f32::from(e.position.x), f32::from(e.position.y) + 4.);
                        v.act(Action::Menu(Menu::Context), w, cx)
                    }),
                );
            for level in 0..depth {
                let lit = selected || path.contains(&id) && level + 1 == depth;
                line = line.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(6. + level as f32 * INDENT + 6.))
                        .w(px(1.))
                        .bg(if lit { t.strong } else { t.border }),
                );
            }
            line.child(if branch {
                v.clickable(
                    SharedString::from(format!("expand-{id}")),
                    Action::Expand(id),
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
            .when_some(comment, |r, c| {
                r.child(div().ml_1().truncate().text_color(t.subtle).child(c))
            })
            .when_some(quoted, |r, q| {
                let text = n.text.clone();
                r.child(
                    row()
                        .ml_1()
                        .min_w_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                                if e.click_count == 2 {
                                    v.select(id);
                                    v.act(
                                        Action::Prompt(
                                            "Edit text",
                                            editing::dom_edit("text", id),
                                            text.clone(),
                                        ),
                                        w,
                                        cx,
                                    )
                                }
                            }),
                        )
                        .child(div().text_color(t.subtle).child("\""))
                        .child(div().truncate().text_color(t.text).child(q))
                        .child(div().text_color(t.subtle).child("\"")),
                )
            })
            .when(v.edit.forced.contains_key(&id), |r| {
                r.child(
                    div()
                        .absolute()
                        .left(px(1.))
                        .size(px(5.))
                        .rounded(px(3.))
                        .bg(t.accent),
                )
            })
            .when(n.kind == "element", |r| {
                r.child(
                    div()
                        .ml_1()
                        .text_color(t.tag)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                                if e.click_count == 2 {
                                    v.select(id);
                                    v.act(Action::Editing(editing::EditOp::Html(id)), w, cx)
                                }
                            }),
                        )
                        .child(format!("<{}", n.tag)),
                )
            })
            .children(
                n.props
                    .iter()
                    .filter(|(k, _)| k.as_str() != "class" || n.classes.is_empty())
                    .map(|(k, v)| (k.as_str(), v.clone()))
                    .chain((!n.classes.is_empty()).then(|| ("class", n.classes.join(" "))))
                    .map(|(name, value)| {
                        let (rename, edit) = (name.to_owned(), name.to_owned());
                        let current = value.clone();
                        row()
                            .ml(px(7.))
                            .child(
                                div()
                                    .text_color(t.attr)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                                            if e.click_count == 2 {
                                                let mut req = editing::dom_edit("rename-attr", id);
                                                req["name"] = rename.clone().into();
                                                v.select(id);
                                                v.act(
                                                    Action::Prompt(
                                                        "Rename attribute · empty removes it",
                                                        req,
                                                        rename.clone(),
                                                    ),
                                                    w,
                                                    cx,
                                                )
                                            }
                                        }),
                                    )
                                    .child(name.to_owned()),
                            )
                            .child(div().text_color(t.subtle).child("=\""))
                            .child(
                                div()
                                    .text_color(t.value)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                                            if e.click_count == 2 {
                                                let mut req = editing::dom_edit("attr", id);
                                                req["name"] = edit.clone().into();
                                                v.select(id);
                                                v.act(
                                                    Action::Prompt(
                                                        "Edit attribute value",
                                                        req,
                                                        current.clone(),
                                                    ),
                                                    w,
                                                    cx,
                                                )
                                            }
                                        }),
                                    )
                                    .child(value.replace('"', "&quot;")),
                            )
                            .child(div().text_color(t.subtle).child("\""))
                    }),
            )
            .when(n.kind == "element", |r| {
                r.child(div().text_color(t.tag).child(">"))
            })
            .when_some(inline, |r, text| {
                let child = if n.text.is_empty() {
                    shown(n, all).next().map_or(id, |c| c.id)
                } else {
                    id
                };
                let current = text.clone();
                r.child(
                    div()
                        .truncate()
                        .text_color(t.text)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                                if e.click_count == 2 {
                                    v.act(
                                        Action::Prompt(
                                            "Edit text",
                                            editing::dom_edit("text", child),
                                            current.clone(),
                                        ),
                                        w,
                                        cx,
                                    )
                                }
                            }),
                        )
                        .child(text),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(t.tag)
                        .child(format!("</{}>", n.tag)),
                )
            })
            .when_some(n.truncated, |r, count| {
                r.child(
                    div()
                        .ml_2()
                        .px_1()
                        .rounded(px(3.))
                        .bg(t.hover)
                        .text_color(t.muted)
                        .text_size(px(11.))
                        .child(format!("{count} more")),
                )
            })
        }));
    let path = v.path();
    let last = path.len().saturating_sub(1);
    let crumbs = row()
        .h(px(28.))
        .px_1()
        .border_t_1()
        .border_color(t.border)
        .bg(t.bar)
        .id("breadcrumbs")
        .overflow_x_scroll()
        .track_scroll(&v.scrolls.item("breadcrumbs", &format!("{:?}", v.selected)))
        .children(path.into_iter().enumerate().filter_map(|(i, id)| {
            let node = find(v.root()?, id)?;
            Some(
                row()
                    .child(
                        v.button(label(node), Action::Select(id), cx)
                            .h(px(22.))
                            .px(px(6.))
                            .font_family(t.mono)
                            .text_size(px(11.))
                            .text_color(if i == last { t.text } else { t.muted })
                            .when(i == last, |b| b.bg(t.selection)),
                    )
                    .when(i < last, |r| {
                        r.child(icon(Icon::ChevronRight).size(px(12.)).text_color(t.subtle))
                    }),
            )
        }));
    fill()
        .child(
            v.scroll_item(TREE, &format!("{:?}", v.window), tree)
                .role(Role::Tree),
        )
        .child(crumbs)
}

fn flatten<'a>(
    node: &'a Tree,
    depth: usize,
    expanded: Option<&HashSet<u32>>,
    all: bool,
    rows: &mut Vec<(&'a Tree, usize)>,
) {
    rows.push((node, depth));
    if expanded.is_none_or(|e| e.contains(&node.id)) && inline_text(node, all).is_none() {
        for child in shown(node, all) {
            flatten(child, depth + 1, expanded, all, rows)
        }
    }
}
impl Inspector {
    pub fn rows(&self) -> Vec<(&Tree, usize)> {
        let mut rows = vec![];
        if let Some(root) = self.root() {
            flatten(
                root,
                0,
                Some(&self.expanded),
                self.settings.internal,
                &mut rows,
            )
        }
        rows
    }
    pub fn all_rows(&self) -> Vec<(&Tree, usize)> {
        let mut rows = vec![];
        if let Some(root) = self.root() {
            flatten(root, 0, None, self.settings.internal, &mut rows)
        }
        rows
    }
    pub fn tree(&self, cx: &Context<Self>) -> Div {
        tree_view(self, cx)
    }
}
