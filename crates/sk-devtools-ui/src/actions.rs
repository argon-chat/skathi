use super::*;
use crate::sources::{SourceOp, SOURCES};
use sk_editor::{EditorValue, Selection as Caret};

#[derive(Clone, Debug)]
pub enum Action {
    Panel(usize),
    Section(usize),
    Send(Value),
    Prompt(&'static str, Value, String),
    Submit,
    Confirm(Confirm),
    /// Opens the confirmation of `clear-data` with its choices.
    ClearSiteData,
    ClearChoice(&'static str),
    Accept,
    Filter(String),
    Sort(usize),
    NetTab(usize),
    Format(usize),
    Source(String),
    CopyText(String),
    CopyCurl,
    Side(usize),
    Pin(Option<bool>),
    Pick,
    Drawer,
    Clear,
    Search,
    Refresh,
    Reconnect,
    Menu(Menu),
    Choose(usize),
    Select(u32),
    Expand(u32),
    Toggle(u32, usize),
    Edit(String),
    Fold(u32),
    Object(String),
    Copy,
    SelectAll,
    Run,
    Close,
    Min,
    Max,
    Split,
    Escape,
    Perf(crate::performance::PerfOp),
    Mem(crate::memory::MemOp),
    Heap(crate::heap::HeapOp),
    Rec(crate::recording::RecOp),
    RowMenu(Vec<(String, Action)>),
    Options(Vec<(String, Action)>),
    Settings(bool),
    Setting(Setting),
    /// One of the `rendering` overlays, on or off.
    Overlay(&'static str),
    Comp(crate::components::CompOp),
    Issue(crate::issues::IssueOp),
    Debug(crate::sources::SourceOp),
    Log(LogOp),
    Net(NetOp),
    Editing(crate::editing::EditOp),
    CopyPath,
    ScrollIntoView,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Setting {
    Internal,
    Awake,
    Timestamps,
    PreserveLog,
}
impl Inspector {
    fn window_choices(&self) -> Vec<(u64, String)> {
        let Some(ws) = &self.model.windows else {
            return vec![];
        };
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let mut pending = Vec::new();
        for top in ws
            .windows
            .iter()
            .filter(|w| w.owner.is_none())
            .chain(&ws.windows)
        {
            pending.push((top, 0));
            while let Some((w, depth)) = pending.pop() {
                if !seen.insert(w.id) {
                    continue;
                }
                let indent = "  ".repeat(depth);
                let arrow = if depth > 0 { "↳ " } else { "" };
                rows.push((w.id, format!("{indent}{arrow}{}  {}", w.kind, w.title)));
                pending.extend(
                    ws.windows
                        .iter()
                        .rev()
                        .filter(|child| child.owner == Some(w.id))
                        .map(|child| (child, depth + 1)),
                );
            }
        }
        rows
    }

    pub fn choices(&self, cx: &App) -> Vec<String> {
        match self.menu {
            Some(Menu::Palette) => {
                let needle = self.field.read(cx).text().to_lowercase();
                PANELS
                    .iter()
                    .copied()
                    .chain(COMMANDS.iter().map(|(name, _)| *name))
                    .filter(|s| s.to_lowercase().contains(&needle))
                    .map(|s| s.to_string())
                    .collect()
            }
            Some(Menu::Windows) => self
                .window_choices()
                .into_iter()
                .map(|(_, label)| label)
                .collect(),
            Some(Menu::Levels) => ["All levels", "log", "info", "warn", "error", "debug"]
                .map(String::from)
                .to_vec(),
            Some(Menu::Sources) => self.sources(),
            Some(Menu::Files) => self
                .found_files(self.field.read(cx).text())
                .into_iter()
                .map(|(label, _)| label)
                .collect(),
            Some(Menu::Actions) => self.menu_items.iter().map(|(l, _)| l.clone()).collect(),
            Some(Menu::Context) => {
                let items = self.context_items().into_iter();
                items.map(|item| item.label).collect()
            }
            Some(Menu::Completion) => self
                .completion
                .as_ref()
                .map(|c| c.items.clone())
                .unwrap_or_default(),
            _ => vec![],
        }
    }
    fn choose(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.menu == Some(Menu::Files) {
            let mut found = self.found_files(self.field.read(cx).text());
            if i < found.len() {
                let (_, file) = found.swap_remove(i);
                self.act(Action::Debug(SourceOp::Open(file, None)), w, cx)
            }
            self.menu = None;
            self.focus.focus(w, cx);
            return;
        }
        let Some(choice) = self.choices(cx).get(i).cloned() else {
            return;
        };
        let menu = self.menu.take();
        match menu {
            Some(Menu::Palette) => {
                self.focus.focus(w, cx);
                if let Some(action) = command(&choice) {
                    self.act(action, w, cx)
                }
            }
            Some(Menu::Windows) => {
                if let Some(&(id, _)) = self.window_choices().get(i) {
                    self.switch(id)
                }
            }
            Some(Menu::Levels | Menu::Sources) => {
                self.stick_logs();
                let value = if i == 0 { String::new() } else { choice };
                if menu == Some(Menu::Levels) {
                    self.level = value
                } else {
                    self.act(Action::Source(value), w, cx)
                }
                self.selection = Selection::default();
            }
            Some(Menu::Actions) => {
                if let Some((_, action)) = self.menu_items.get(i).cloned() {
                    self.act(action, w, cx)
                }
            }
            Some(Menu::Context) => {
                if let Some(item) = self.context_items().into_iter().nth(i) {
                    self.act(item.action, w, cx)
                }
            }
            Some(Menu::Completion) => {
                if let Some(c) = self.completion.take() {
                    let mut text: Vec<_> = self
                        .shared
                        .core
                        .borrow()
                        .doc()
                        .text()
                        .encode_utf16()
                        .collect();
                    let at = self.shared.core.borrow().selection().head;
                    if c.from <= at && at <= text.len() {
                        text.splice(c.from..at, choice.encode_utf16());
                        self.set_code(&String::from_utf16_lossy(&text), w, cx);
                        self.shared
                            .core
                            .borrow_mut()
                            .set_selection(Caret::caret(c.from + choice.encode_utf16().count()));
                    }
                }
            }
            _ => {}
        }
    }
    fn set_code(&mut self, value: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            editor.set_value(EditorValue::plain(value), w, cx)
        });
        self.shared
            .core
            .borrow_mut()
            .set_selection(Caret::caret(value.encode_utf16().count()));
        self.editor.focus_handle(cx).focus(w, cx)
    }
    fn field(&mut self, value: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.writes += 1;
        self.field.update(cx, |f, cx| {
            f.sync_value(value, self.writes, cx);
            f.focus(w, cx)
        });
    }
    pub fn type_text(
        &mut self,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.field.read(cx).is_focused(w) {
            let f = self.field.read(cx);
            let mut s = f.text().to_string();
            s.replace_range(f.selected_range(), text);
            self.field(&s, w, cx);
            self.changed(&s);
        } else if self.watch_field.read(cx).is_focused(w) {
            let f = self.watch_field.read(cx);
            let mut s = f.text().to_string();
            s.replace_range(f.selected_range(), text);
            self.write_watch(&s, w, cx);
        } else if !self.mini_aot() && self.editor.focus_handle(cx).is_focused(w) {
            let sel = self.shared.core.borrow().selection();
            let mut s: Vec<_> = self
                .shared
                .core
                .borrow()
                .doc()
                .text()
                .encode_utf16()
                .collect();
            s.splice(sel.from()..sel.to(), text.encode_utf16());
            self.set_code(&String::from_utf16_lossy(&s), w, cx);
        } else {
            return Err("Focus a text field first".into());
        }
        Ok(())
    }
    pub fn changed(&mut self, text: &str) {
        self.cursor = 0;
        if self.search && self.menu.is_none() {
            if self.panel == 2 {
                self.tools.net.search = text.to_lowercase();
            } else if self.panel == 4 {
                self.heap.filter = text.to_lowercase()
            } else if self.panel == 1 {
                self.stick_logs();
                self.filter = text.to_lowercase();
                self.selection = Selection::default()
            } else {
                self.needle = text.into();
                self.query_hits.clear();
                self.matches.clear();
                if text.is_empty() {
                    return;
                }
                if self.depth < MAX_DEPTH {
                    self.depth = MAX_DEPTH;
                    self.refresh()
                }
                self.client
                    .request(json!({"cmd":"query","selector":text,"quiet":true,"ids":true}));
                self.match_nodes(true)
            }
        }
    }
    pub fn sync_awake(&mut self) {
        if self.version >= 2 {
            self.client
                .request(json!({"cmd":"awake","on":self.settings.awake}))
        }
    }
    fn pick(&mut self) {
        self.picking = !self.picking;
        self.client.request(
            json!({"cmd":"pick","op":if self.picking{"start"}else{"stop"},"window":self.window}),
        );
    }
    fn evaluate(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let code = self.shared.core.borrow().doc().text().to_string();
        if self.mini_aot() || code.trim().is_empty() {
            return;
        }
        self.errors[1] = None;
        self.log("input", code.clone());
        self.client
            .request(json!({"cmd":"eval","js":code,"node":self.selected,"source":self.source}));
        self.history.push(code);
        self.history_at = self.history.len();
        self.draft.clear();
        self.set_code("", w, cx)
    }
    /// Whether the app can do what is to be confirmed, and there is something to do.
    pub fn may(&self, confirm: &Confirm) -> bool {
        let req = &confirm.req;
        if req["cmd"] == "clear-data" {
            self.has("clear-data") && SITE_DATA.iter().any(|(key, ..)| req[*key] == true)
        } else {
            req["op"] == "remove" || self.has("clear-data")
        }
    }
    pub fn act(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Send(req) => self.send_tool(req),
            Action::Section(i) => {
                self.tools.section = i;
                self.load_panel()
            }
            Action::Source(s) => {
                self.source = s;
                self.tools.detail = None;
                self.selection = Selection::default();
                if self.panel == 5 {
                    self.act(Action::Panel(1), w, cx)
                }
            }
            Action::Prompt(title, req, value) => {
                self.texts.borrow_mut().clear();
                self.menu = Some(Menu::Value);
                self.tools.prompt = Some((title, req));
                self.field(&value, w, cx);
                self.field.update(cx, |f, cx| f.select_all_text(cx));
            }
            Action::Submit => {
                if let Some((_, req)) = self.tools.prompt.clone()
                    && matches!(
                        req["cmd"].as_str(),
                        Some(
                            "dom-edit"
                                | "components"
                                | "emulate"
                                | "editor"
                                | "net-custom"
                                | "net-block"
                                | "breakpoint"
                        )
                    )
                {
                    self.tools.prompt = None;
                    self.menu = None;
                    self.focus.focus(w, cx);
                    let text = self.field.read(cx).text().to_string();
                    self.submit_special(req, text, w, cx);
                } else if let Some((_, mut req)) = self.tools.prompt.take() {
                    let key = if req["cmd"] == "dialog" {
                        "paths"
                    } else if req["cmd"] == "trace" {
                        "label"
                    } else {
                        "value"
                    };
                    req[key] = self.field.read(cx).text().to_string().into();
                    self.menu = None;
                    self.focus.focus(w, cx);
                    if req["cmd"] == "new-key" {
                        let key = text(&req["value"]);
                        self.act(
                            Action::Prompt(
                                "New value",
                                sk_devtools_client::storage(&text(&req["area"]), &key, Some("")),
                                String::new(),
                            ),
                            w,
                            cx,
                        );
                    } else {
                        self.send_tool(req);
                    }
                }
            }
            Action::Confirm(confirm) => {
                self.texts.borrow_mut().clear();
                self.menu = Some(Menu::Confirm);
                self.tools.confirm = Some(confirm);
                self.focus.focus(w, cx);
            }
            Action::ClearSiteData => {
                let mut req = json!({"cmd":"clear-data"});
                for (key, ..) in SITE_DATA {
                    req[key] = true.into()
                }
                let confirm = Confirm {
                    title: "Clear site data".into(),
                    body: if self.has("clear-data") {
                        "Deletes what this app stored on this computer. This cannot be undone."
                    } else {
                        "Unavailable: this app runs a Skathi that cannot clear its data from here."
                    }
                    .into(),
                    button: "Clear",
                    req,
                };
                self.act(Action::Confirm(confirm), w, cx)
            }
            Action::ClearChoice(key) => {
                if let Some(confirm) = &mut self.tools.confirm {
                    confirm.req[key] = (confirm.req[key] != true).into()
                }
            }
            Action::Accept => {
                if self.tools.confirm.as_ref().is_some_and(|c| self.may(c))
                    && let Some(confirm) = self.tools.confirm.take()
                {
                    self.menu = None;
                    self.focus.focus(w, cx);
                    self.send_tool(confirm.req)
                }
            }
            Action::Filter(kind) => self.tools.net.kind = kind,
            Action::Sort(i) => self.tools.net.sort(i),
            Action::NetTab(i) => {
                self.tools.tab = i;
                self.tools.format = 0;
                self.poll_frames()
            }
            Action::Format(i) => self.tools.format = i,
            Action::CopyCurl => cx.write_to_clipboard(ClipboardItem::new_string(network::curl(
                self.tools.get("net_detail"),
            ))),
            Action::CopyText(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Action::Panel(i) => {
                self.panel = i;
                self.settings_open = false;
                self.tools.net.search.clear();
                self.heap.filter.clear();
                self.load_panel();
                self.search = false;
                self.menu = None;
                self.filter.clear();
                self.needle.clear();
                self.matches.clear();
                self.stick_logs();
                if i == SOURCES {
                    self.load_sources(cx)
                }
                if i == 1 && !self.mini_aot() {
                    self.editor.focus_handle(cx).focus(w, cx)
                } else {
                    self.focus.focus(w, cx)
                }
            }
            Action::Side(i) => self.side = i,
            Action::Choose(i) => self.choose(i, w, cx),
            Action::Pin(pin) => {
                self.pin = pin;
                self.settings.dark = pin;
                self.settings.save()
            }
            Action::Settings(open) => {
                self.settings_open = open;
                self.menu = None;
                self.search = false;
                if open && self.version >= 2 {
                    self.client.request(json!({"cmd":"awake"}));
                    self.send_tool(json!({"cmd":"emulate"}));
                    if self.has("rendering") {
                        self.send_tool(json!({"cmd":"rendering"}))
                    }
                }
            }
            Action::Overlay(name) => {
                if self.has("rendering") {
                    let on = self.tools.get("rendering")[name] == true;
                    self.send_tool(json!({"cmd":"rendering", name: !on}))
                } else {
                    self.act(Action::Settings(true), w, cx)
                }
            }
            Action::Setting(Setting::Internal) => {
                self.settings.internal = !self.settings.internal;
                self.settings.save()
            }
            Action::Setting(Setting::Awake) => {
                self.settings.awake = !self.settings.awake;
                self.settings.save();
                self.sync_awake()
            }
            Action::Setting(Setting::Timestamps) => {
                self.stick_logs();
                self.settings.timestamps = !self.settings.timestamps;
                self.settings.save()
            }
            Action::Setting(Setting::PreserveLog) => self.preserve_log(!self.settings.preserve_log),
            Action::Pick => self.pick(),
            Action::Drawer => {
                self.stick_logs();
                if self.panel == 1 {
                    self.panel = 0;
                    self.drawer = false
                }
                self.drawer = !self.drawer;
                if self.drawer && !self.mini_aot() {
                    self.editor.focus_handle(cx).focus(w, cx)
                } else {
                    self.focus.focus(w, cx)
                }
            }
            Action::Clear => self.clear_logs(),
            Action::Search => {
                if self.drawer && self.editor.focus_handle(cx).is_focused(w) {
                    self.panel = 1;
                }
                if !self.searchable() {
                    return;
                }
                self.search = true;
                self.menu = None;
                let s = self.search_text();
                self.field(&s, w, cx);
                self.field.update(cx, |f, cx| f.select_all_text(cx))
            }
            Action::Refresh => {
                self.refresh();
                self.load_panel();
                self.load_sources(cx)
            }
            Action::Reconnect => self.client.reconnect(),
            Action::Menu(menu) => {
                if !matches!(menu, Menu::Context | Menu::Actions) {
                    self.anchor = ((self.mouse.0 - 12.).max(8.), self.mouse.1 + 14.);
                }
                self.cursor = 0;
                self.menu = Some(menu);
                if menu == Menu::Sources {
                    self.client.request(json!({"cmd":"sources"}));
                }
                if matches!(menu, Menu::Palette | Menu::Files) {
                    self.field("", w, cx)
                }
            }
            Action::Select(id) => {
                self.select(id);
                self.focus.focus(w, cx)
            }
            Action::Expand(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                    if let Some(node) = self.root().and_then(|r| find(r, id))
                        && node.truncated.is_some()
                    {
                        self.client.request(json!({"cmd":"tree","node":id,"depth":INITIAL_DEPTH,"seq":self.model.seq,"window":self.window}));
                        if self.depth < MAX_DEPTH {
                            self.depth = (self.depth + INITIAL_DEPTH).min(MAX_DEPTH);
                            self.refresh()
                        }
                    }
                }
            }
            Action::Toggle(rule, index) => self.client.request(
                json!({"cmd":"style-toggle","rule":rule,"index":index,"node":self.style_node()}),
            ),
            Action::Edit(s) => {
                self.menu = Some(Menu::Declaration);
                self.field(&s, w, cx);
                if let Some((name, _)) = s.split_once(": ") {
                    self.field.update(cx, |field, cx| {
                        field.set_selection_range_utf16(
                            name.encode_utf16().count() + 2..s.encode_utf16().count(),
                            false,
                            cx,
                        )
                    });
                }
            }
            Action::Fold(id) => {
                if !self.folds.remove(&id) {
                    self.folds.insert(id);
                }
            }
            Action::Object(seq) => {
                if !self.objects.remove(&seq) {
                    self.objects.insert(seq);
                }
            }
            Action::Copy => self.copy(cx),
            Action::SelectAll => {
                self.select_all();
            }
            Action::Run => self.evaluate(w, cx),
            Action::Close => w.remove_window(),
            Action::Min => w.minimize_window(),
            Action::Max => w.zoom_window(),
            Action::Split => {
                self.split = if self.split > 0.45 {
                    0.3
                } else {
                    self.split + 0.1
                }
            }
            Action::Escape => {
                self.key("escape", w, cx);
            }
            Action::Perf(op) => self.perf_op(op),
            Action::Mem(op) => self.mem_op(op),
            Action::Heap(op) => self.heap_op(op, cx),
            Action::Rec(op) => self.rec_op(op, cx),
            Action::Options(items) => self.open_menu(items),
            Action::RowMenu(mut items) => {
                let selected = self.selected_text();
                if !selected.is_empty() {
                    items.insert(0, ("Copy selection".into(), Action::CopyText(selected)));
                }
                self.open_menu(items)
            }
            Action::Comp(op) => self.comp_op(op),
            Action::Issue(op) => self.issue_op(op, cx),
            Action::Debug(op) => self.source_op(op, w, cx),
            Action::Log(LogOp::Show(place)) => self.show_place(place, w, cx),
            Action::Log(op) => self.log_op(op, cx),
            Action::Net(op) => self.net_op(op, w, cx),
            Action::Editing(op) => self.edit_op(op, w, cx),
            Action::CopyPath => {
                let text = self
                    .path()
                    .into_iter()
                    .filter_map(|id| find(self.root()?, id).map(model::label))
                    .collect::<Vec<_>>()
                    .join(" > ");
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            Action::ScrollIntoView if self.mini_aot() => self.client.request(json!({
                "cmd": "dom-edit", "op": "scroll-into-view", "node": self.style_node(),
            })),
            Action::ScrollIntoView => self.client.request(json!({
                "cmd": "eval", "source": "main", "node": self.style_node(), "silent": true,
                "js": "$0.scrollIntoView({block:\"center\",inline:\"nearest\"})",
            })),
        }
        cx.notify();
    }
    fn submit_special(&mut self, req: Value, text: String, w: &mut Window, cx: &mut Context<Self>) {
        match req["cmd"].as_str() {
            Some(cmd @ ("net-custom" | "net-block")) => self.net_prompt(cmd, text, w, cx),
            Some("editor") => self.log_op(LogOp::Editor(text.trim().to_owned()), cx),
            Some("breakpoint") => self.edit_breakpoint(&req, &text, cx),
            Some("components") => self.comp_op(crate::components::CompOp::Edit {
                section: crate::tools::text(&req["section"]),
                path: serde_json::from_value(req["path"].clone()).unwrap_or_default(),
                value: text,
            }),
            Some("emulate") if req["dpr"].is_number() => {
                match text.trim().replace(',', ".").parse::<f64>() {
                    Ok(dpr) if dpr > 0. => self.send_tool(json!({"cmd":"emulate","dpr":dpr})),
                    _ => {
                        self.errors[5] =
                            Some("Enter the ratio as a number, for example 1.25.".into())
                    }
                }
            }
            Some("emulate") => {
                let size: Vec<f64> = text
                    .split(['x', 'X', '×', ' ', ','])
                    .filter_map(|n| n.trim().parse().ok())
                    .collect();
                if let [width, height] = size[..] {
                    self.send_tool(json!({"cmd":"emulate","width":width,"height":height}))
                } else {
                    self.errors[5] =
                        Some("Enter the size as width×height, for example 1024×768.".into())
                }
            }
            _ => {
                if let Some(req) = self.edit_submit(req, text) {
                    self.send_tool(req)
                }
            }
        }
    }
    pub fn searchable(&self) -> bool {
        self.panel < 3 || (self.panel == 4 && self.heap.open)
    }
    fn search_text(&self) -> String {
        match self.panel {
            1 => self.filter.clone(),
            2 => self.tools.net.search.clone(),
            4 => self.heap.filter.clone(),
            _ => self.needle.clone(),
        }
    }
    pub fn key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let editor = !self.mini_aot() && self.editor.focus_handle(cx).is_focused(w);
        let watch = self.watch_field.read(cx).is_focused(w);
        let field = [&self.field, &self.style_field, &self.comp_field]
            .iter()
            .any(|f| f.read(cx).is_focused(w))
            || watch;
        let code = self.code.focus_handle(cx).is_focused(w);
        let paused = self.paused().is_some();
        let pending = std::mem::take(&mut self.completing);
        let typing = editor || field || code || self.settings_open;
        if self.panel == 0
            && !typing
            && matches!(self.menu, None | Some(Menu::Context))
            && let Some(action) = self.context_key(key)
        {
            self.menu = None;
            self.act(action, w, cx);
            return true;
        }
        let action = match key {
            "escape" | "esc" if pending => return true,
            "f12" => return true,
            "enter" if watch && self.menu.is_none() => Action::Debug(SourceOp::SaveWatch),
            "escape" | "esc" if watch && self.menu.is_none() => Action::Debug(SourceOp::LeaveWatch),
            "escape" | "esc" => {
                if let Some(menu) = self.menu.take() {
                    if menu == Menu::Completion {
                        self.completion = None;
                    } else {
                        if self.search {
                            let s = self.search_text();
                            self.field(&s, w, cx)
                        } else {
                            self.focus.focus(w, cx)
                        }
                    }
                } else if self.settings_open {
                    self.settings_open = false;
                } else if self.search {
                    self.search = false;
                    self.needle.clear();
                    self.matches.clear();
                    self.stick_logs();
                    self.filter.clear();
                    self.tools.net.search.clear();
                    self.heap.filter.clear();
                    self.focus.focus(w, cx)
                } else if self.panel == 2 && self.tools.detail.take().is_some() {
                    self.tools.data.remove("net_detail");
                } else if self.panel == 3 && self.tools.data.remove("frame").is_some() {
                    self.tools.frame = None;
                } else if self.panel == 4 && self.heap.close_object() {
                } else if self.panel == 5 && self.tools.back() {
                } else if self.picking {
                    self.pick()
                } else {
                    return false;
                }
                cx.notify();
                return true;
            }
            "ctrl+shift+p" => Action::Menu(Menu::Palette),
            "ctrl+shift+c" => Action::Pick,
            "ctrl+`" | "ctrl+backtick" => Action::Drawer,
            "ctrl+l" => Action::Clear,
            "ctrl+f" => Action::Search,
            "ctrl+p" => Action::Menu(Menu::Files),
            "f8" if paused || self.panel == SOURCES => Action::Debug(SourceOp::Go),
            "f9" if self.panel == SOURCES => Action::Debug(SourceOp::ToggleHere),
            "f10" if paused => Action::Debug(SourceOp::Step("over")),
            "f11" if paused => Action::Debug(SourceOp::Step("into")),
            "shift+f11" if paused => Action::Debug(SourceOp::Step("out")),
            "ctrl+c" if !editor && !field && !code => Action::Copy,
            "ctrl+a" if !editor && !field && !code && self.menu.is_none() => Action::SelectAll,
            "ctrl+1" | "ctrl+2" | "ctrl+3" | "ctrl+4" | "ctrl+5" | "ctrl+6" | "ctrl+7"
            | "ctrl+8" | "ctrl+9" => Action::Panel((key.as_bytes()[5] - b'1') as usize),
            "ctrl+z" if !editor && !field && self.menu.is_none() => {
                Action::Editing(crate::editing::EditOp::Undo)
            }
            "enter" if self.menu == Some(Menu::Value) => Action::Submit,
            "enter" if self.menu == Some(Menu::Declaration) => {
                let text = self.field.read(cx).text();
                let Some((property, value)) = text.split_once(':') else {
                    self.errors[0] = Some("Enter property: value".into());
                    cx.notify();
                    return true;
                };
                self.client.request(json!({
                    "cmd": "style-set", "property": property.trim(),
                    "value": value.trim().trim_end_matches(';'), "node": self.style_node(),
                }));
                self.menu = None;
                self.focus.focus(w, cx);
                cx.notify();
                return true;
            }
            // The focused checkbox or button takes it.
            "enter" if self.menu == Some(Menu::Confirm) => return false,
            "up" | "down" if self.menu.is_some() => {
                let n = self.choices(cx).len().max(1);
                self.cursor = (self.cursor + if key == "up" { n - 1 } else { 1 }) % n;
                cx.notify();
                return true;
            }
            "enter" if self.menu.is_some() => Action::Choose(self.cursor),
            "tab" if self.menu == Some(Menu::Completion) => Action::Choose(self.cursor),
            "enter" if field && self.search => {
                if !self.matches.is_empty() {
                    let i = self
                        .matches
                        .iter()
                        .position(|id| Some(*id) == self.selected)
                        .map_or(0, |i| (i + 1) % self.matches.len());
                    self.select(self.matches[i]);
                    cx.notify();
                }
                return true;
            }
            "enter" if editor => Action::Run,
            "tab" | "ctrl+space"
                if editor
                    && !paused
                    && (self.source.is_empty() || self.source == "main")
                    && self.version >= 2 =>
            {
                self.completing = true;
                let core = self.shared.core.borrow();
                self.client.request(json!({"cmd":"complete","node":self.selected,"text":core.doc().text(),"cursor":core.selection().head}));
                return true;
            }
            "up" | "down"
                if editor && !self.history.is_empty() && {
                    let core = self.shared.core.borrow();
                    let text = core.doc().text();
                    let caret = core.selection().head;
                    let edge = if key == "up" {
                        text.split('\n')
                            .next()
                            .unwrap_or_default()
                            .encode_utf16()
                            .count()
                            >= caret
                    } else {
                        text.rsplit_once('\n')
                            .is_none_or(|(prefix, _)| caret > prefix.encode_utf16().count())
                    };
                    edge && core.selection().from() == core.selection().to()
                } =>
            {
                if self.history_at == self.history.len() {
                    if key == "down" {
                        return false;
                    }
                    self.draft = self.shared.core.borrow().doc().text().to_owned();
                }
                self.history_at = if key == "up" {
                    self.history_at.saturating_sub(1)
                } else {
                    (self.history_at + 1).min(self.history.len())
                };
                self.set_code(
                    &self
                        .history
                        .get(self.history_at)
                        .unwrap_or(&self.draft)
                        .clone(),
                    w,
                    cx,
                );
                return true;
            }
            "tab" | "shift+tab" => {
                if key == "tab" {
                    w.focus_next(cx);
                } else {
                    w.focus_prev(cx);
                }
                return true;
            }
            "shift+f10" => Action::Menu(Menu::Context),
            "up" | "down" | "left" | "right" if self.panel == 0 && !editor && !field => {
                let rows = self.rows();
                let Some(i) = rows.iter().position(|(n, _)| Some(n.id) == self.selected) else {
                    return false;
                };
                let id = rows[i].0.id;
                match key {
                    "left" if !self.expanded.contains(&id) => {
                        Action::Select(*self.path().iter().rev().nth(1).unwrap_or(&id))
                    }
                    "left" => Action::Expand(id),
                    "right" if !self.expanded.contains(&id) => Action::Expand(id),
                    "up" => Action::Select(rows[i.saturating_sub(1)].0.id),
                    _ => Action::Select(rows[(i + 1).min(rows.len() - 1)].0.id),
                }
            }
            _ => {
                self.completion = None;
                if self.menu == Some(Menu::Completion) {
                    self.menu = None;
                    cx.notify()
                }
                return false;
            }
        };
        self.act(action, w, cx);
        true
    }
}
