use super::*;
use sk_devtools_proto::issues::{Issue, Issues};

pub const ISSUES: usize = 7;

#[derive(Default)]
pub struct IssuesView {
    pub list: Option<Issues>,
    pub by_file: bool,
    pub open: HashSet<String>,
    pub waiting: bool,
    pub stale: bool,
}

#[derive(Clone, Debug)]
pub enum IssueOp {
    Group(bool),
    Open(String),
    /// Selects the element and filters Styles to the property the finding names.
    Reveal(u32, Option<String>),
    Docs(String),
}

fn kind_title(kind: &str) -> &'static str {
    match kind {
        "css" => "Unsupported CSS",
        "framework" => "Framework features",
        "deprecation" => "Deprecations",
        _ => "Host advisories",
    }
}

const KINDS: [&str; 4] = ["css", "compat", "framework", "deprecation"];

impl Inspector {
    pub fn issues_refresh(&mut self) {
        if self.issues.waiting {
            self.issues.stale = true;
            return;
        }
        self.issues.waiting = true;
        self.issues.stale = false;
        self.send_tool(json!({"cmd":"issues"}));
    }

    pub fn issues_reply(&mut self, data: Value) {
        self.issues.waiting = false;
        self.issues.list = serde_json::from_value(data).ok();
        if self.issues.stale {
            self.issues_refresh();
        }
    }

    pub fn issue_count(&self) -> usize {
        self.issues.list.as_ref().map_or(0, |l| l.issues.len())
    }

    pub fn issue_op(&mut self, op: IssueOp, cx: &mut Context<Self>) {
        match op {
            IssueOp::Group(by_file) => self.issues.by_file = by_file,
            IssueOp::Open(id) => {
                if !self.issues.open.remove(&id) {
                    self.issues.open.insert(id);
                }
            }
            IssueOp::Reveal(node, property) => {
                self.panel = 0;
                self.side = 0;
                self.style_needle = property.clone().unwrap_or_default();
                self.writes += 1;
                let text = self.style_needle.clone();
                let writes = self.writes;
                self.style_field
                    .update(cx, |f, cx| f.sync_value(&text, writes, cx));
                self.select(node);
            }
            IssueOp::Docs(url) => cx.open_url(&url),
        }
    }

    pub fn issues_state(&self) -> Value {
        json!(self.issues.list.as_ref().map(|l| l
            .issues
            .iter()
            .map(|i| json!({"id":i.id,"kind":i.kind,"code":i.code,"property":i.property,"file":i.file,"line":i.line,"nodes":i.nodes}))
            .collect::<Vec<_>>()))
    }

    fn issue_row(&self, issue: &Issue, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let open = self.issues.open.contains(&issue.id);
        let error = issue.severity == "error";
        let place = issue.file.as_ref().map(|f| {
            let name = f.rsplit(['/', '\\']).next().unwrap_or(f);
            match issue.line {
                Some(line) => format!("{name}:{line}"),
                None => name.to_owned(),
            }
        });
        let head = self
            .clickable(
                SharedString::from(format!("issue-{}", issue.id)),
                Action::Issue(IssueOp::Open(issue.id.clone())),
                cx,
            )
            .aria_label(SharedString::from(issue.title.clone()))
            .aria_expanded(open)
            .rounded(px(0.))
            .min_h(px(28.))
            .px_3()
            .gap_2()
            .hover(move |s| s.bg(t.hover))
            .child(
                icon(if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                })
                .size(px(12.))
                .text_color(t.subtle),
            )
            .child(
                icon(if error { Icon::Error } else { Icon::Warning })
                    .size(px(14.))
                    .text_color(if error { t.error } else { t.warn }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.selectable(issue.title.clone()).on_button()),
            )
            .when_some(issue.property.clone(), |r, p| {
                r.child(
                    div()
                        .flex_none()
                        .font_family(t.mono)
                        .text_size(px(11.))
                        .text_color(t.property)
                        .child(self.selectable(p).on_button()),
                )
            })
            .when(!issue.nodes.is_empty(), |r| {
                r.child(self.badge(
                    format!(
                        "{} element{}",
                        issue.nodes.len(),
                        if issue.nodes.len() == 1 { "" } else { "s" }
                    ),
                    t.accent,
                ))
            })
            .when_some(place, |r, p| {
                r.child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(t.subtle)
                        .child(self.selectable(p).on_button()),
                )
            });
        let mut block = column()
            .border_b_1()
            .border_color(t.border.opacity(0.6))
            .child(head);
        if open {
            let mut body = column()
                .pl(px(46.))
                .pr_3()
                .pb_2()
                .gap_2()
                .child(
                    div()
                        .text_color(t.text)
                        .child(self.selectable(issue.message.clone())),
                )
                .when_some(issue.help.clone(), |c, h| {
                    c.child(div().text_color(t.muted).child(self.selectable(h)))
                });
            if let Some(file) = &issue.file {
                body = body.child(
                    row()
                        .gap_2()
                        .text_color(t.muted)
                        .child(icon(Icon::File).size(px(14.)))
                        .child(div().font_family(t.mono).text_size(px(11.)).child(
                            self.selectable(match (issue.line, issue.column) {
                                (Some(l), Some(c)) => format!("{file}:{l}:{c}"),
                                (Some(l), None) => format!("{file}:{l}"),
                                _ => file.clone(),
                            }),
                        )),
                );
            }
            if !issue.nodes.is_empty() {
                let names: Vec<_> = issue
                    .nodes
                    .iter()
                    .take(24)
                    .map(|&id| {
                        let label = self
                            .root()
                            .and_then(|r| find(r, id))
                            .map(model::label)
                            .unwrap_or_else(|| format!("node {id}"));
                        self.button(
                            label,
                            Action::Issue(IssueOp::Reveal(id, issue.property.clone())),
                            cx,
                        )
                        .h(px(22.))
                        .font_family(t.mono)
                        .text_size(px(11.))
                        .bg(t.hover)
                    })
                    .collect();
                body = body.child(row().flex_wrap().gap_1().children(names));
                if issue.nodes.len() > 24 {
                    body = body.child(
                        div()
                            .text_color(t.subtle)
                            .child(format!("and {} more", issue.nodes.len() - 24)),
                    );
                }
            }
            if let Some(docs) = &issue.docs {
                body = body.child(
                    row().child(
                        self.labeled(
                            Icon::Info,
                            "Read about it",
                            Action::Issue(IssueOp::Docs(docs.clone())),
                            cx,
                        )
                        .text_color(t.accent),
                    ),
                );
            }
            block = block.child(body);
        }
        block
    }

    pub fn issues_panel(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let count = self.issue_count();
        let bar = self
            .toolbar()
            .child(div().pl_1().text_color(t.muted).child("Group by"))
            .child(self.chip(
                "Kind",
                !self.issues.by_file,
                Action::Issue(IssueOp::Group(false)),
                cx,
            ))
            .child(self.chip(
                "File",
                self.issues.by_file,
                Action::Issue(IssueOp::Group(true)),
                cx,
            ))
            .child(div().flex_1())
            .child(div().text_color(t.muted).child(format!(
                "{count} issue{}",
                if count == 1 { "" } else { "s" }
            )))
            .child(self.tip(
                self.icon_button(Icon::Refresh, "Refresh issues", Action::Refresh, cx),
                "Refresh",
            ));
        let Some(list) = &self.issues.list else {
            return fill().child(bar).child(self.empty(
                Icon::Flag,
                "Reading issues…",
                "Findings load in a moment.",
            ));
        };
        if list.issues.is_empty() {
            return fill().child(bar).child(self.empty(
                Icon::Check,
                "No issues",
                "Nothing in this app's stylesheets or calls is unsupported, ignored or deprecated so far.",
            ));
        }
        let mut groups: Vec<(String, Vec<&Issue>)> = Vec::new();
        if self.issues.by_file {
            let mut map: BTreeMap<String, Vec<&Issue>> = BTreeMap::new();
            for issue in &list.issues {
                map.entry(
                    issue
                        .file
                        .clone()
                        .unwrap_or_else(|| "Seen while running".into()),
                )
                .or_default()
                .push(issue);
            }
            groups.extend(map);
        } else {
            for kind in KINDS {
                let items: Vec<_> = list.issues.iter().filter(|i| i.kind == kind).collect();
                if !items.is_empty() {
                    groups.push((kind_title(kind).to_owned(), items));
                }
            }
        }
        let mut content = column();
        for (title, items) in groups {
            content = content.child(
                self.heading(title)
                    .gap_2()
                    .child(self.badge(items.len().to_string(), t.muted)),
            );
            for issue in items {
                content = content.child(self.issue_row(issue, cx));
            }
        }
        fill().child(bar).child(self.scroll(
            if self.issues.by_file {
                "issues-by-file"
            } else {
                "issues"
            },
            content,
        ))
    }
}
