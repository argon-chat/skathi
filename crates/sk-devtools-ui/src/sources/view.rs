use super::{watch::Watch, *};
use gpui::{Edges, Size};
use sk_elements::editor::{
    editor, EditorHandlers, EditorOptions, GutterStyle, LineNumberStyle, RunStyle,
};
use sk_elements::{Scrollbar, ScrollbarStyle};
use std::rc::Rc;

/// Where the marks of a line are, left of its number.
const MARKS: f32 = 20.;
const DEEPEST: usize = 24;
/// About the height of the box at a line. Less room than this below the line puts it above.
const BOX: f32 = 132.;
/// The list of breakpoints gets this much more than its share if that shows all of it: a last row that
/// is cut says too little of what is below.
const LARGEST_ROW: Pixels = px(48.);

pub const SECTIONS: [&str; 4] = ["breakpoints", "watches", "stack", "scopes"];
const LOCAL: &str = "Local";

/// One line of the scopes, in the order they are drawn.
pub struct Row {
    /// Stays the same from one pause to the next, so that what is open stays open.
    pub path: String,
    pub name: String,
    pub text: String,
    pub object: Option<String>,
    look: Look,
    depth: usize,
    open: bool,
}
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Scope,
    Word,
    Number,
    String,
    Object,
    Note,
}

fn shown(value: &proto::Value) -> (Look, String) {
    let text = &value.text;
    let size = value.size.unwrap_or_default();
    match &*value.kind {
        "string" => {
            let more = size > text.encode_utf16().count() as f64;
            let text = text.replace('\n', "\\n");
            (
                Look::String,
                format!("\"{text}{}\"", if more { "…" } else { "" }),
            )
        }
        "number" => (Look::Number, text.clone()),
        "bigint" => (Look::Number, format!("{}n", text.trim_end_matches('n'))),
        "undefined" | "null" => (Look::Word, value.kind.clone()),
        "function" => (Look::Object, format!("ƒ {text}()")),
        "object" => {
            let class = if value.class.is_empty() {
                "Object"
            } else {
                &value.class
            };
            let text = match (value.size, &**text) {
                (Some(size), "") => format!("{class}({size})"),
                (None, "") => class.to_owned(),
                (_, message) => format!("{class}: {message}"),
            };
            (Look::Object, text)
        }
        _ => (Look::Word, text.clone()),
    }
}

fn scope_name(scope: &proto::Scope) -> String {
    let name = match &*scope.kind {
        "closure" if scope.local => LOCAL,
        "closure" => "Closure",
        "block" => "Block",
        "catch" => "Catch",
        "with" => "With",
        "function-name" => "Function name",
        "module" => "Module",
        "script" => "Script",
        _ => "Global",
    };
    if scope.local || scope.function.is_empty() {
        name.into()
    } else {
        format!("{name} ({})", scope.function)
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}
fn short(place: &proto::Place) -> String {
    let named = place.file.as_ref().or(place.module.as_ref());
    format!("{}:{}", file_name(named.unwrap_or(&place.url)), place.line)
}

impl Inspector {
    fn flipped(&self, path: &str) -> bool {
        self.sources.flipped.contains(path)
    }
    pub fn values(&self) -> Vec<Row> {
        let mut rows = vec![];
        let Some(scopes) = &self.sources.scopes else {
            return rows;
        };
        let mut this = Some(&scopes.this).filter(|this| this.kind != "undefined");
        let mut names = HashSet::new();
        for scope in &scopes.scopes {
            if scope.variables.is_empty()
                && scope.object.is_none()
                && !(scope.local && this.is_some())
            {
                continue;
            }
            let name = scope_name(scope);
            // The engine keeps the arguments of a function in a scope of their own.
            let more = name == LOCAL && names.contains(LOCAL);
            let mut path = name.clone();
            while !more && !names.insert(path.clone()) {
                path.push('\'')
            }
            let open = scope.local != self.flipped(&path);
            if !more {
                rows.push(Row {
                    path: path.clone(),
                    name,
                    text: String::new(),
                    object: scope.object.clone(),
                    look: Look::Scope,
                    depth: 0,
                    open,
                });
            }
            if !open {
                continue;
            }
            for variable in &scope.variables {
                let path = format!("{path}/{}", variable.name);
                match &variable.value {
                    Some(value) => self.value(&mut rows, path, &variable.name, value, 1),
                    None => rows.push(note(path, &variable.name, "not declared yet", 1)),
                }
            }
            if let Some(more) = scope.total.filter(|n| *n as usize > scope.variables.len()) {
                rows.push(all_of(&path, scope.variables.len(), more, 1))
            }
            if let Some(this) = this.take_if(|_| scope.local) {
                self.value(&mut rows, format!("{path}/this"), "this", this, 1)
            }
            if let Some(object) = &scope.object {
                self.properties(&mut rows, &path, object, 1)
            }
        }
        rows
    }
    fn value(
        &self,
        rows: &mut Vec<Row>,
        path: String,
        name: &str,
        value: &proto::Value,
        depth: usize,
    ) {
        let (look, text) = shown(value);
        let object = value.object.clone().filter(|_| depth < DEEPEST);
        let open = object.is_some() && self.flipped(&path);
        rows.push(Row {
            path: path.clone(),
            name: name.into(),
            text,
            object: object.clone(),
            look,
            depth,
            open,
        });
        if let Some(object) = object.filter(|_| open) {
            self.properties(rows, &path, &object, depth + 1)
        }
    }
    fn properties(&self, rows: &mut Vec<Row>, path: &str, object: &str, depth: usize) {
        let Some(found) = self.sources.properties.get(object) else {
            return;
        };
        let (hidden, plain): (Vec<_>, Vec<_>) = found.properties.iter().partition(|p| p.hidden);
        for property in plain.into_iter().chain(hidden) {
            let name = &property.name;
            let path = format!("{path}/{name}");
            match &property.value {
                Some(value) => self.value(rows, path, name, value, depth),
                None if property.getter.is_some() => {
                    rows.push(note(path, name, "getter, not called", depth))
                }
                None if property.setter.is_some() => rows.push(note(path, name, "setter", depth)),
                None => rows.push(note(path, name, "known only once read", depth)),
            }
        }
        if found.total as usize > found.properties.len() {
            rows.push(all_of(path, found.properties.len(), found.total, depth))
        }
        if let Some(prototype) = found.prototype.as_ref().filter(|p| p.object.is_some()) {
            let path = format!("{path}/[[Prototype]]");
            self.value(rows, path, "[[Prototype]]", prototype, depth)
        }
    }
    /// A watch and what is open of its value.
    pub fn watch_rows(&self, watch: &Watch) -> Vec<Row> {
        let path = format!("watch {}", watch.id);
        let mut rows = vec![];
        match &watch.value {
            Some(Ok(value)) => self.value(&mut rows, path, &watch.text, value, 0),
            Some(Err(why)) => rows.push(note(path, &watch.text, why, 0)),
            None => rows.push(note(path, &watch.text, "", 0)),
        }
        rows
    }
    pub fn all_values(&self) -> Vec<Row> {
        let watches = self.sources.watches.list.iter();
        let mut rows: Vec<_> = watches.flat_map(|watch| self.watch_rows(watch)).collect();
        rows.extend(self.values());
        rows
    }
    /// The open objects, by path.
    pub fn open_objects(&self) -> Vec<(String, String)> {
        let rows = self.all_values().into_iter().filter(|row| row.open);
        rows.filter_map(|row| Some((row.path, row.object?)))
            .collect()
    }

    // -- the bar of a paused app ----------------------------------------------------------------------

    /// What a panel does and does not do while the app stands still.
    fn while_paused(&self) -> Option<String> {
        if !self.window_paused() {
            return None;
        }
        Some(match self.panel {
            0 => "Elements shows the app as it was when it paused. Styles of other elements and edits wait until it resumes.".into(),
            1 => format!(
                "What you enter runs in {}, with its variables.",
                self.paused_in()?
            ),
            2 => "New requests are listed. Those of the app get their answer when it resumes.".into(),
            3 => "The app draws nothing while paused. A recording cannot start or stop until it resumes.".into(),
            4 => "Memory cannot be measured while the app is paused.".into(),
            5 => "Application shows what it read before the pause. It cannot read or change anything until the app resumes.".into(),
            crate::components::COMPONENTS => "Components shows the app as it was when it paused. State can be changed in Sources or once it resumes.".into(),
            _ => return None,
        })
    }
    pub fn paused_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let t = self.theme;
        let paused = self.paused()?;
        let reason = match (&*paused.reason, &paused.dom) {
            (_, Some(change)) => elements::about(change, paused.attribute.as_deref()),
            ("breakpoint", _) => "Paused at a breakpoint".into(),
            ("exception", _) => "Paused at an exception".into(),
            ("debugger-statement", _) => "Paused at a debugger statement".into(),
            _ => "Paused".into(),
        };
        let thrown = paused.exception.as_ref().map(|value| shown(value).1);
        let place = match &paused.place {
            Some(place) => format!("{} · {}", named(&paused.function), short(place)),
            None => named(&paused.function),
        };
        let place = match &*self.sources.context {
            MAIN => place,
            context => format!("{} · {place}", self.context_name(context)),
        };
        let step = |glyph, label: &'static str, key, kind| {
            let action = Action::Debug(SourceOp::Step(kind));
            self.tip_key(self.icon_button(glyph, label, action, cx), label, Some(key))
        };
        let elsewhere = self.panel != SOURCES || self.settings_open;
        let bar = row()
            .h(px(32.))
            .pl_3()
            .pr_2()
            .gap_2()
            .child(icon(Icon::Pause).size(px(14.)).text_color(t.warn))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child(reason),
            )
            .when_some(thrown, |r, thrown| {
                r.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(t.error)
                        .child(self.selectable(thrown)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(t.mono)
                    .text_color(t.muted)
                    .child(self.selectable(place)),
            )
            .when(elsewhere, |r| {
                let show = Action::Debug(SourceOp::ShowPause);
                r.child(self.button("Show in Sources", show, cx).flex_none())
            })
            // The toolbar of Sources has them right below.
            .when(elsewhere, |r| {
                r.child(step(Icon::StepOver, "Step over", "F10", "over"))
                    .child(step(Icon::StepInto, "Step into", "F11", "into"))
                    .child(step(Icon::StepOut, "Step out", "Shift+F11", "out"))
            })
            .child(self.tip_key(
                self.primary("Resume", Action::Debug(SourceOp::Go), cx),
                "Resume",
                Some("F8"),
            ));
        let note = self.while_paused().filter(|_| !self.settings_open);
        Some(
            column()
                .flex_none()
                .bg(t.warn.opacity(if t.dark { 0.12 } else { 0.1 }))
                .border_b_1()
                .border_color(t.border)
                .child(bar)
                .when_some(note, |c, note| {
                    c.child(
                        div()
                            .px_3()
                            .pb(px(6.))
                            .text_color(t.muted)
                            .child(self.selectable(note)),
                    )
                }),
        )
    }

    // -- the panel ----------------------------------------------------------------------------------------

    pub fn sources_panel(&mut self, cx: &mut Context<Self>) -> Div {
        self.watch_files(cx);
        if self.sources.held && self.breakpoint_prompt().is_none() {
            self.show_frame(cx)
        }
        self.reveal();
        let why = self.why_no_debugger();
        let debugs = why.is_none();
        let refusal = self.sources.refusal.as_deref().map(sentence);
        fill()
            .child(self.sources_toolbar(cx))
            .when_some(why.or(refusal), |c, why| {
                c.child(
                    row()
                        .min_h(px(32.))
                        .px_3()
                        .py_1()
                        .gap_2()
                        .bg(self.theme.bar)
                        .border_b_1()
                        .border_color(self.theme.border)
                        .text_color(self.theme.muted)
                        .child(icon(Icon::Info).size(px(14.)))
                        .child(div().flex_1().min_w_0().child(self.selectable(why))),
                )
            })
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(!self.sources.narrow, |r| r.child(self.file_list(cx)))
                    .child(self.code_column(cx))
                    .when(debugs, |r| {
                        r.child(self.splitter(cx)).child(
                            column()
                                .w(relative(self.split))
                                .min_w(px(220.))
                                .h_full()
                                .flex_shrink_0()
                                .child(self.debugger_column(cx)),
                        )
                    }),
            )
    }
    fn sources_toolbar(&self, cx: &Context<Self>) -> Div {
        let v = &self.sources;
        let on = Action::Debug(SourceOp::Debugger(!v.on));
        let tool = |glyph, label: &'static str, key, op, can: bool| {
            let button = self.icon_button(glyph, label, Action::Debug(op), cx);
            self.tip_key(button.when(!can, |b| b.opacity(0.4)), label, Some(key))
        };
        let paused = v.paused.is_some();
        let modes = Exceptions::ALL
            .map(|(mode, _, label)| (label.to_owned(), Action::Debug(SourceOp::Exceptions(mode))));
        let contexts = v.contexts.iter().map(|c| {
            let mut label = self.context_name(&c.context);
            if c.unavailable.is_some() {
                label += " (cannot be debugged)";
            } else if self.paused_at(&c.context).is_some() {
                label += " (paused)";
            }
            (label, Action::Debug(SourceOp::Context(c.context.clone())))
        });
        let contexts: Vec<_> = contexts.collect();
        self.toolbar()
            .when(self.debugs(), |r| {
                r.when(contexts.len() > 1, |r| {
                    let shown = self.context_name(&v.context);
                    let picker = self.dropdown(&shown, Action::Options(contexts), cx);
                    r.child(self.tip(picker, "What the debugger shows: the window, a worker or an isolate"))
                        .child(self.divider())
                })
                .child(if paused {
                    tool(Icon::Play, "Resume", "F8", SourceOp::Go, true)
                } else {
                    tool(Icon::Pause, "Pause", "F8", SourceOp::Go, !v.requested)
                })
                .child(tool(Icon::StepOver, "Step over", "F10", SourceOp::Step("over"), paused))
                .child(tool(Icon::StepInto, "Step into", "F11", SourceOp::Step("into"), paused))
                .child(tool(Icon::StepOut, "Step out", "Shift+F11", SourceOp::Step("out"), paused))
                .child(self.divider())
                .child(self.dropdown(
                    v.exceptions.names().1,
                    Action::Options(modes.to_vec()),
                    cx,
                ))
                .child(self.tip(
                    self.chip("Debugger", v.on, on, cx),
                    if v.on {
                        "The app stops at breakpoints and `debugger` statements. It runs slower meanwhile."
                    } else {
                        "Off: nothing stops the app, and it runs at full speed."
                    },
                ))
                .when(v.requested && !paused, |r| {
                    let t = self.theme;
                    r.child(div().text_color(t.muted).child("Pauses at the next script that runs…"))
                })
            })
            .child(div().flex_1())
            .child(self.tip_key(
                self.icon_button(Icon::Search, "Open a file", Action::Menu(Menu::Files), cx),
                "Open a file by name",
                Some("Ctrl+P"),
            ))
    }
    fn file_list(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let files = self.files();
        let common = common_folder(files.iter().map(|f| &*f.url)).len();
        let mut list = column().py_1();
        let mut last = None;
        for file in files {
            let label = &file.url[common..];
            let (folder, name) = label.rsplit_once('/').unwrap_or(("", label));
            let closed = self.sources.closed.contains(folder);
            if last.as_deref() != Some(folder) && !folder.is_empty() {
                let glyph = if closed {
                    Icon::ChevronRight
                } else {
                    Icon::ChevronDown
                };
                list = list.child(
                    self.clickable(
                        SharedString::from(format!("folder-{folder}")),
                        Action::Debug(SourceOp::Folder(folder.into())),
                        cx,
                    )
                    .aria_label(SharedString::from(folder.to_owned()))
                    .aria_expanded(!closed)
                    .h(px(22.))
                    .px_2()
                    .gap_1()
                    .text_color(t.muted)
                    .hover(move |s| s.bg(t.hover))
                    .child(icon(glyph).size(px(12.)).text_color(t.subtle))
                    .child(div().min_w_0().truncate().child(folder.to_owned())),
                );
            }
            last = Some(folder.to_owned());
            if closed {
                continue;
            }
            let open = self.sources.open.as_ref();
            let selected = open.is_some_and(|open| open.file == file);
            let mut set = self.sources.breakpoints.iter();
            let stops = set.any(|b| b.url == file.url);
            let name = name.to_owned();
            list = list.child(
                self.clickable(
                    SharedString::from(format!("file-{}", file.url)),
                    Action::Debug(SourceOp::Open(file.clone(), None)),
                    cx,
                )
                .aria_label(SharedString::from(name.clone()))
                .aria_selected(selected)
                .h(px(22.))
                .pl(px(if folder.is_empty() { 10. } else { 24. }))
                .pr_2()
                .gap(px(6.))
                .when(selected, |b| b.bg(t.selected))
                .when(!selected, |b| b.hover(move |s| s.bg(t.hover)))
                .child(icon(Icon::File).size(px(12.)).text_color(t.subtle))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .when(stops, |b| {
                    b.child(div().size(px(6.)).flex_none().rounded(px(3.)).bg(t.error))
                }),
            );
        }
        column()
            .w(px(200.))
            .h_full()
            .flex_none()
            .bg(t.sunken)
            .border_r_1()
            .border_color(t.border)
            .child(self.scroll("files", list))
    }
    fn code_column(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let Some(open) = &self.sources.open else {
            return if !self.debugs() || self.sources.on {
                self.empty(
                    Icon::File,
                    "No sources",
                    "This app runs from a package without its source files. Run it with `sk dev` to see them.",
                )
            } else {
                self.empty(
                    Icon::File,
                    "The app runs from a package",
                    "Its code is one script, which can be read with the debugger on. The app runs slower meanwhile. With `sk dev` you see your own files.",
                )
                .child(
                    self.primary("Turn on the debugger", Action::Debug(SourceOp::Debugger(true)), cx)
                        .mt_2(),
                )
            };
        };
        let url = &open.file.url;
        let note = if open.outdated && self.paused().is_some() {
            Some("Edited since. The paused app runs this version.")
        } else if self.lacks_symbols() {
            Some("Its source map is not beside the app.")
        } else if open.unmapped.is_some() {
            Some("Compiled code: this file has no source map.")
        } else if open.cut {
            Some("Long lines are cut.")
        } else {
            None
        };
        let marked = self.sources.marked.map(|(line, _)| line);
        let line = marked.or(open.found).unwrap_or(1);
        let header = row()
            .h(px(28.))
            .pl_3()
            .pr_1()
            .gap_2()
            .bg(t.bar)
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .min_w(px(80.))
                    .truncate()
                    .child(self.selectable(url.clone())),
            )
            .when_some(note, |r, note| {
                r.child(div().min_w_0().truncate().text_color(t.warn).child(note))
            })
            .child(div().flex_1())
            .when(self.lacks_symbols(), |r| {
                let choose = Action::Debug(SourceOp::Symbols);
                r.child(self.tip(
                    self.button("Choose its symbols…", choose, cx),
                    "Name the .sk/symbols folder that `sk build` or `sk publish` wrote with this build",
                ))
            })
            .when_some(open.path.clone(), |r, file| {
                let place = sk_devtools_proto::console::Place {
                    file,
                    line,
                    column: 1,
                };
                r.child(self.tip(
                    self.icon_button(
                        Icon::Pencil,
                        "Open in the editor",
                        Action::Log(LogOp::Open(place)),
                        cx,
                    ),
                    "Open in your editor",
                ))
            });
        fill().child(header).child(match &open.loaded {
            Some(Ok(())) => self.code(open, cx).into_any_element(),
            Some(Err(why)) => self
                .empty(Icon::File, "Nothing to show", why)
                .into_any_element(),
            None => fill().into_any_element(),
        })
    }
    /// Where the box for a line goes: its left edge, its width, and the distance of its top from the top
    /// of the window or of its bottom from the bottom.
    pub fn at_line(&self, line: u32, window: Size<Pixels>) -> Option<(f32, f32, Result<f32, f32>)> {
        let open = self
            .sources
            .open
            .as_ref()
            .filter(|_| self.panel == SOURCES)?;
        let handle = self.scrolls.item(CODE, &open.file.url);
        let view = handle.bounds();
        let (top, bottom) = (f32::from(view.top()), f32::from(view.bottom()));
        if bottom - top < LINE {
            return None;
        }
        let y = top + f32::from(handle.offset().y) + line.saturating_sub(1) as f32 * LINE;
        let y = y.clamp(top, bottom - LINE);
        let left = f32::from(view.left()) + gutter_width(open);
        let width = (f32::from(view.right()) - left - 12.).clamp(260., 480.);
        let height = f32::from(window.height);
        let below = height - y - LINE;
        let place = if below >= BOX || below >= y {
            Ok(y + LINE + 2.)
        } else {
            Err(height - y + 2.)
        };
        Some((left, width, place))
    }
    fn code(&self, open: &Open, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let gutter = gutter_width(open);
        let prompted = self.breakpoint_prompt();
        let color = |color| RunStyle {
            color: Some(color),
            ..Default::default()
        };
        let line = |color| RunStyle {
            background: Some(color),
            ..Default::default()
        };
        let lines = [
            ("paused".to_owned(), line(t.warn.opacity(0.24))),
            ("waits".to_owned(), line(t.accent.opacity(0.16))),
            ("found".to_owned(), line(t.accent.opacity(0.16))),
        ];
        let options = EditorOptions {
            font_size: px(12.),
            read_only: true,
            tab_index: Some(0),
            text_color: t.text,
            selection_color: t.selected,
            wrap: false,
            decorations: Rc::new(
                [
                    (highlight::COMMENT.into(), color(t.subtle)),
                    (highlight::STRING.into(), color(t.string)),
                    (highlight::NUMBER.into(), color(t.number)),
                    (highlight::KEYWORD.into(), color(t.keyword)),
                    (highlight::TAG.into(), color(t.tag)),
                    (highlight::ATTR.into(), color(t.attr)),
                ]
                .into_iter()
                .chain(lines.clone())
                .collect(),
            ),
            gutter: GutterStyle {
                declared: true,
                width: Some(px(gutter)),
                padding: Edges {
                    left: px(MARKS),
                    ..Default::default()
                },
                numbers: Some(LineNumberStyle {
                    run: color(t.subtle),
                    align: gpui::TextAlign::Right,
                }),
                cells: Rc::new(HashMap::from(lines)),
                ..Default::default()
            },
            ..Default::default()
        };
        let height = open.lines as f32 * LINE;
        let content = div().child(
            column()
                .relative()
                .w_full()
                .h(px(height))
                .font_family(t.mono)
                .line_height(px(LINE))
                .when_some(prompted, |c, line| {
                    c.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(line.saturating_sub(1) as f32 * LINE))
                            .h(px(LINE))
                            .bg(t.accent.opacity(0.16)),
                    )
                })
                .child(editor(
                    &self.code,
                    options,
                    EditorHandlers::default(),
                    vec![],
                    cx,
                ))
                .when(self.debugs(), |c| c.child(self.gutter(open, gutter, cx))),
        );
        self.scroll_item(CODE, &open.file.url, content)
    }
    /// The marks beside the lines, and the clicks that set them.
    fn gutter(&self, open: &Open, width: f32, cx: &Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let at = |line: u32| px(line.saturating_sub(1) as f32 * LINE + (LINE - 10.) / 2.);
        let line_of = |v: &Self, y: Pixels| {
            let at = v.code_text.geometry.borrow().from_window(point(px(0.), y));
            let line = (f32::from(at.y) / LINE).floor() + 1.;
            let lines = v.sources.open.as_ref().map_or(0, |open| open.lines);
            (line >= 1. && line <= lines as f32).then_some(line as u32)
        };
        let here = |b: &&Breakpoint| b.url == open.file.url;
        let mut taken = HashSet::new();
        let marks = self.sources.breakpoints.iter().filter(here).map(|b| {
            taken.insert(b.shown());
            let (color, what) = match &b.kind {
                Kind::Stop => (t.error, "Stops here".to_owned()),
                Kind::When(text) => (t.warn, format!("Stops when {text}")),
                Kind::Log(text) => (t.accent, format!("Prints {text}")),
            };
            let what = match b.problem() {
                Some(problem) => format!("{what}. {problem}"),
                None if !b.on => format!("{what}. Turned off."),
                None => what,
            };
            let set = b.set.as_ref().is_some_and(|set| !set.places.is_empty());
            let mark = div()
                .id(("mark", b.id))
                .absolute()
                .left(px(5.))
                .top(at(b.shown()))
                .size(px(10.))
                .rounded(px(if matches!(b.kind, Kind::Log(_)) {
                    2.
                } else {
                    5.
                }))
                .border_1()
                .border_color(color)
                .when(b.on, |m| m.bg(color.opacity(if set { 1. } else { 0.3 })));
            self.tip(mark, what)
        });
        let marks: Vec<_> = marks.collect();
        let paused = self
            .sources
            .marked
            .filter(|(line, top)| *top && !taken.contains(line));
        let hover = self.sources.hover.filter(|line| {
            !taken.contains(line) && paused.is_none_or(|(paused, _)| paused != *line)
        });
        div()
            .id("gutter")
            .absolute()
            .top_0()
            .left_0()
            .w(px(width))
            .h_full()
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                let line = line_of(v, e.position.y);
                if v.sources.hover != line {
                    v.sources.hover = line;
                    cx.notify()
                }
            }))
            .on_hover(cx.listener(|v, over: &bool, _, cx| {
                if !over && v.sources.hover.take().is_some() {
                    cx.notify()
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    if let Some(line) = line_of(v, e.position.y) {
                        v.act(Action::Debug(SourceOp::Toggle(line)), w, cx)
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    if let Some(line) = line_of(v, e.position.y) {
                        v.mouse = (f32::from(e.position.x), f32::from(e.position.y));
                        v.act(Action::Debug(SourceOp::LineMenu(line)), w, cx)
                    }
                }),
            )
            .children(marks)
            .when_some(hover, |g, line| {
                g.child(
                    div()
                        .absolute()
                        .left(px(5.))
                        .top(at(line))
                        .size(px(10.))
                        .rounded(px(5.))
                        .bg(t.error.opacity(0.35)),
                )
            })
            .when_some(paused, |g, (line, _)| {
                let arrow = icon(Icon::Play).size(px(10.)).text_color(t.warn);
                g.child(arrow.absolute().left(px(5.)).top(at(line)))
            })
    }
    /// Scrolls to the line that was asked for, unless it is well in view.
    fn reveal(&mut self) {
        let Some(open) = &mut self.sources.open else {
            return;
        };
        if !matches!(open.loaded, Some(Ok(()))) {
            return;
        }
        let Some(line) = open.reveal.take() else {
            return;
        };
        let handle = self.scrolls.item(CODE, &open.file.url);
        let view = f32::from(handle.bounds().size.height);
        let top = line.saturating_sub(1) as f32 * LINE;
        let from = -f32::from(handle.offset().y);
        let room = LINE * 2.;
        if view == 0. || top < from + room || top + LINE > from + view - room {
            let third = if view == 0. { 160. } else { view / 3. };
            handle.set_offset(point(handle.offset().x, px(-(top - third).max(0.))))
        }
    }

    // -- beside the code ------------------------------------------------------------------------------------

    /// The breakpoints stay in place; the rest scrolls below them.
    fn debugger_column(&self, cx: &mut Context<Self>) -> Div {
        let paused = self.paused().is_some();
        let open = |name: &str| !self.sources.folded.contains(name);
        let list = div()
            .child(self.watches_heading(cx))
            .when(open("watches"), |c| c.child(self.watch_list(cx)))
            .when(paused, |c| {
                c.child(self.folding("stack", "Call stack", None, cx))
                    .when(open("stack"), |c| c.child(self.call_stack(cx)))
                    .child(self.folding("scopes", "Scopes", None, cx))
                    .when(open("scopes"), |c| {
                        c.child(
                            column()
                                .py_1()
                                .children(self.draw_values(self.values(), cx)),
                        )
                    })
            });
        let most = if paused { 0.3 } else { 0.6 };
        let whole = self.sources.whole_list;
        let view = cx.weak_entity();
        let measure = gpui::canvas(
            move |area, _, cx| {
                let _ = view.update(cx, |v, cx| {
                    let rows = v.scrolls.get("breakpoints").bounds_for_item(0);
                    let rows = rows.map_or(px(0.), |rows| rows.size.height);
                    let fits = rows <= area.size.height * most + LARGEST_ROW;
                    if v.sources.whole_list != fits {
                        v.sources.whole_list = fits;
                        cx.notify()
                    }
                });
            },
            |_, _, _, _| {},
        );
        fill()
            .relative()
            .child(self.breakpoints_heading(cx))
            .when(open("breakpoints"), |c| {
                let handle = self.scrolls.get("breakpoints");
                let style = ScrollbarStyle::from_text_color(self.theme.muted).thin();
                c.child(
                    column()
                        .relative()
                        .flex_none()
                        .when(!whole, |c| c.max_h(relative(most)))
                        .child(
                            div()
                                .id("breakpoints")
                                .min_h_0()
                                .overflow_y_scroll()
                                .track_scroll(&handle)
                                .child(self.breakpoint_rows(cx)),
                        )
                        .child(Scrollbar::new("scroll-breakpoints", handle, style)),
                )
            })
            .child(self.scroll("debugger", list))
            .child(measure.absolute().size_full())
    }
    /// A heading that opens and closes what is below it.
    fn folding(
        &self,
        name: &'static str,
        label: &'static str,
        count: Option<usize>,
        cx: &Context<Self>,
    ) -> Div {
        let t = self.theme;
        let open = !self.sources.folded.contains(name);
        let glyph = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        let action = Action::Debug(SourceOp::Section(name));
        let title = self
            .clickable(format!("section-{name}").into(), action, cx)
            .aria_label(label)
            .aria_expanded(open)
            .flex_1()
            .h_full()
            .pl_2()
            .gap_1()
            .rounded(px(0.))
            .hover(move |s| s.text_color(t.text))
            .child(icon(glyph).size(px(12.)).text_color(t.subtle))
            .child(label)
            .when_some(count.filter(|n| *n > 0), |r, n| {
                r.child(div().ml_1().text_color(t.subtle).child(n.to_string()))
            });
        row()
            .flex_none()
            .h(px(28.))
            .pr_1()
            .bg(t.bar)
            .border_b_1()
            .border_color(t.border)
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.muted)
            .child(title)
    }
    fn watches_heading(&self, cx: &Context<Self>) -> Div {
        let add = Action::Debug(SourceOp::Watch(None));
        let count = self.sources.watches.list.len();
        self.folding("watches", "Watches", Some(count), cx)
            .child(self.tip(
                self.icon_button(Icon::Plus, "Add a watch", add, cx),
                "Add an expression",
            ))
    }
    fn watch_list(&self, cx: &mut Context<Self>) -> Div {
        let watches = &self.sources.watches;
        if watches.list.is_empty() && watches.editing.is_none() {
            return div().child(
                self.note("Add an expression to see its value in the selected call at every stop."),
            );
        }
        let mut out = column().py_1();
        for watch in &watches.list {
            if watches.editing == Some(Some(watch.id)) {
                out = out.child(self.watch_input(cx));
                continue;
            }
            let mut rows = self.draw_values(self.watch_rows(watch), cx).into_iter();
            let edit = Action::Debug(SourceOp::Watch(Some(watch.id)));
            let remove = Action::Debug(SourceOp::Unwatch(watch.id));
            out = out
                .children(rows.next().map(|first| {
                    row()
                        .pr_1()
                        .child(first.flex_1().min_w_0())
                        .child(
                            self.icon_button(Icon::Pencil, "Edit the watch", edit, cx)
                                .size(px(20.)),
                        )
                        .child(
                            self.icon_button(Icon::Close, "Remove the watch", remove, cx)
                                .size(px(20.)),
                        )
                }))
                .children(rows);
        }
        if watches.editing == Some(None) {
            out = out.child(self.watch_input(cx))
        }
        out
    }
    fn watch_input(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        div().px_2().py(px(2.)).child(
            row()
                .h(px(24.))
                .px_2()
                .rounded(px(4.))
                .bg(t.surface)
                .border_1()
                .border_color(t.focus)
                .font_family(t.mono)
                .child(div().flex_1().min_w_0().child(sk_elements::text_input(
                    &self.watch_field,
                    sk_elements::TextInputOptions {
                        font_size: px(12.),
                        tab_index: Some(0),
                        placeholder: "A JavaScript expression".into(),
                        text_color: t.text,
                        placeholder_color: t.subtle,
                        caret_color: t.accent,
                        selection_color: t.selected,
                        ..Default::default()
                    },
                    sk_elements::TextInputHandlers::default(),
                    cx,
                ))),
        )
    }
    fn call_stack(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let Some(stack) = &self.sources.stack else {
            return column();
        };
        let line = |id: String, name: String, at: Option<&proto::Place>, action, selected: bool| {
            self.clickable(id.into(), action, cx)
                .aria_label(SharedString::from(name.clone()))
                .aria_selected(selected)
                .h(px(22.))
                .px_3()
                .gap_2()
                .rounded(px(0.))
                .when(selected, |b| b.bg(t.selected))
                .when(!selected, |b| b.hover(move |s| s.bg(t.hover)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(t.mono)
                        .child(self.selectable(name)),
                )
                .children(at.map(|place| {
                    div()
                        .flex_none()
                        .max_w(relative(0.5))
                        .truncate()
                        .text_color(t.subtle)
                        .child(short(place))
                }))
        };
        let mut out = column().py_1();
        let mut frames = stack.frames.iter().peekable();
        while let Some(frame) = frames.next() {
            let first = frame.frame;
            let mut hidden = 1;
            if frame.internal && frame.frame != stack.selected {
                let ahead = frames.clone();
                hidden += ahead
                    .take_while(|f| f.internal && f.frame != stack.selected)
                    .count();
                if !self.sources.unfolded.contains(&first) {
                    let label = match hidden {
                        1 => "1 call outside the app".to_owned(),
                        n => format!("{n} calls outside the app"),
                    };
                    let action = Action::Debug(SourceOp::Frames(first));
                    out = out.child(
                        self.clickable(format!("fold-{first}").into(), action, cx)
                            .aria_label(SharedString::from(label.clone()))
                            .h(px(22.))
                            .px_3()
                            .gap_1()
                            .text_color(t.subtle)
                            .hover(move |s| s.bg(t.hover))
                            .child(icon(Icon::ChevronRight).size(px(12.)))
                            .child(label),
                    );
                    for _ in 1..hidden {
                        frames.next();
                    }
                    continue;
                }
            }
            let group = std::iter::once(frame).chain((1..hidden).filter_map(|_| frames.next()));
            for frame in group {
                let action = Action::Debug(SourceOp::Frame(frame.frame));
                let row = line(
                    format!("frame-{}", frame.frame),
                    named(&frame.function),
                    frame.place.as_ref(),
                    action,
                    frame.frame == stack.selected,
                );
                out = out.child(row.when(frame.internal, |r| r.text_color(t.muted)));
            }
        }
        if stack.total as usize > stack.frames.len() {
            out = out.child(self.note(format!(
                "The first {} of {} calls.",
                stack.frames.len(),
                stack.total
            )));
        }
        for (i, call) in stack.awaiting.iter().enumerate() {
            if i == 0 {
                out = out.child(
                    row()
                        .h(px(22.))
                        .px_3()
                        .gap_2()
                        .text_size(px(11.))
                        .text_color(t.subtle)
                        .child(div().flex_none().child("Waiting at an await"))
                        .child(div().flex_1().h(px(1.)).bg(t.border)),
                );
            }
            let (id, name) = (format!("awaiting-{i}"), named(&call.function));
            let place = call.place.as_ref();
            out = out.child(match place {
                Some(at) => {
                    let open = SourceOp::Open(self.file_of(at), Some(at.line));
                    line(id, name, place, Action::Debug(open), false).into_any_element()
                }
                None => row().h(px(22.)).px_3().child(name).into_any_element(),
            });
        }
        out
    }
    fn draw_values(&self, values: Vec<Row>, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let t = self.theme;
        values
            .into_iter()
            .map(|value| {
                let scope = value.look == Look::Scope;
                let color = match value.look {
                    Look::Scope | Look::Object => t.text,
                    Look::Word => t.keyword,
                    Look::Number => t.number,
                    Look::String => t.string,
                    Look::Note => t.subtle,
                };
                let opens = scope || value.object.is_some();
                let glyph = if value.open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                };
                let body = |r: Stateful<Div>| {
                    r.min_h(px(20.))
                        .pl(px(8. + value.depth as f32 * 12.))
                        .pr_2()
                        .gap_1()
                        .rounded(px(0.))
                        .child(
                            row()
                                .w(px(12.))
                                .flex_none()
                                .text_color(t.subtle)
                                .when(opens, |r| r.child(icon(glyph).size(px(12.)))),
                        )
                        .when(scope, |r| {
                            r.child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(value.name.clone()),
                            )
                        })
                        .when(!scope, |r| {
                            let empty = value.text.is_empty();
                            r.font_family(t.mono)
                                .when(!value.name.is_empty(), |r| {
                                    let name = div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(if empty { t.muted } else { t.property })
                                        .child(self.selectable(value.name.clone()));
                                    let colon = div().flex_none().text_color(t.subtle).child(":");
                                    r.child(
                                        row()
                                            .max_w(relative(if empty { 1. } else { 0.5 }))
                                            .min_w_0()
                                            .child(name)
                                            .when(!empty, |r| r.child(colon)),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(color)
                                        .child(self.selectable(value.text.clone())),
                                )
                        })
                };
                if opens {
                    let flip = SourceOp::Flip(value.path.clone(), value.object.clone());
                    let id = SharedString::from(format!("value-{}", value.path));
                    body(
                        self.clickable(id, Action::Debug(flip), cx)
                            .aria_label(SharedString::from(value.name.clone()))
                            .aria_expanded(value.open)
                            .hover(move |s| s.bg(t.hover)),
                    )
                } else {
                    body(row().id(SharedString::from(format!("value-{}", value.path))))
                }
            })
            .collect()
    }
    fn breakpoints_heading(&self, cx: &Context<Self>) -> Div {
        let count = self.sources.breakpoints.len() + self.sources.elements.len();
        self.folding("breakpoints", "Breakpoints", Some(count), cx)
            .when(count > 0, |r| {
                r.child(self.tip(
                    self.icon_button(
                        Icon::Trash,
                        "Remove all breakpoints",
                        Action::Debug(SourceOp::RemoveAll),
                        cx,
                    ),
                    "Remove all",
                ))
            })
    }
    fn breakpoint_rows(&self, cx: &Context<Self>) -> Div {
        let (t, v) = (self.theme, &self.sources);
        if v.breakpoints.is_empty() && v.elements.is_empty() {
            return div()
                .child(self.note(
                    "Click beside a line number to stop there. Right-click for a condition, or to print without stopping. The menu of an element in Elements stops before it changes.",
                ));
        }
        let lines = v.breakpoints.iter().map(|b| {
            let label = format!("{}:{}", file_name(&b.url), b.shown());
            let (color, detail) = match &b.kind {
                Kind::Stop => (t.error, None),
                Kind::When(text) => (t.warn, Some(format!("if {text}"))),
                Kind::Log(text) => (t.accent, Some(format!("print {text}"))),
            };
            let detail = detail.map(|text| div().font_family(t.mono).child(self.selectable(text)));
            let problem = b.problem().filter(|_| v.on);
            self.breakpoint_row(b.id, label, b.on, color, detail, problem, cx)
        });
        let elements = v.elements.iter().map(|stop| {
            let detail = div().child(self.selectable(stop.detail().to_owned()));
            let problem = stop.problem.as_deref();
            let label = stop.label.clone();
            self.breakpoint_row(
                stop.id,
                label,
                stop.active,
                t.error,
                Some(detail),
                problem,
                cx,
            )
        });
        column().py_1().children(lines).children(elements)
    }
    #[allow(clippy::too_many_arguments)]
    fn breakpoint_row(
        &self,
        id: u64,
        label: String,
        on: bool,
        color: Hsla,
        detail: Option<Div>,
        problem: Option<&str>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let turn = Action::Debug(SourceOp::Turn(id, !on));
        let check = self
            .clickable(format!("turn-{id}").into(), turn, cx)
            .role(Role::CheckBox)
            .aria_label(SharedString::from(label.clone()))
            .aria_toggled(on.into())
            .size(px(14.))
            .flex_none()
            .justify_center()
            .rounded(px(3.))
            .border_color(if on { color } else { t.strong })
            .when(on, |c| {
                let tick = icon(Icon::Check).size(px(10.)).text_color(t.on_accent);
                c.bg(color).child(tick)
            });
        let remove = Action::Debug(SourceOp::Remove(id));
        let problem = problem.map(str::to_owned);
        let reveal = Action::Debug(SourceOp::Reveal(id));
        self.clickable(format!("breakpoint-{id}").into(), reveal, cx)
            .aria_label(SharedString::from(label.clone()))
            .items_start()
            .py(px(2.))
            .pl_3()
            .pr_1()
            .gap_2()
            .rounded(px(0.))
            .hover(move |s| s.bg(t.hover))
            .child(div().pt(px(4.)).child(check))
            .child(
                column()
                    .flex_1()
                    .pt(px(2.))
                    .child(
                        div()
                            .truncate()
                            .when(!on, |d| d.text_color(t.muted))
                            .child(self.selectable(label)),
                    )
                    .children(detail.map(|detail| detail.truncate().text_color(t.muted)))
                    .children(
                        problem.map(|text| div().text_color(t.warn).child(self.selectable(text))),
                    ),
            )
            .child(
                self.icon_button(Icon::Close, "Remove breakpoint", remove, cx)
                    .size(px(20.)),
            )
    }
}

fn gutter_width(open: &Open) -> f32 {
    let digits = open.lines.to_string().len().max(2);
    MARKS + digits as f32 * 7. + 12.
}
fn note(path: String, name: &str, text: &str, depth: usize) -> Row {
    Row {
        path,
        name: name.into(),
        text: text.into(),
        object: None,
        look: Look::Note,
        depth,
        open: false,
    }
}
fn all_of(path: &str, shown: usize, total: u32, depth: usize) -> Row {
    let text = format!("The first {shown} of {total}");
    note(format!("{path}/…"), "", &text, depth)
}
