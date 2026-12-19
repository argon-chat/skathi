use super::*;
use sk_editor::{EditorValue, Selection as Caret};

#[derive(Clone, Debug)]
pub enum Action {
    Panel(usize),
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
    Object(u64),
    Copy,
    Run,
    Close,
    Min,
    Max,
    Split,
    Escape,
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
                rows.push((
                    w.id,
                    format!("{indent}{arrow}{}  {}  #{}", w.kind, w.title, w.id),
                ));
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
            Some(Menu::Sources) => ["All sources", "Console", "Host", "Evaluation"]
                .map(String::from)
                .to_vec(),
            Some(Menu::Context) => ["Copy path", "Add declaration", "Refresh"]
                .map(String::from)
                .to_vec(),
            Some(Menu::Completion) => self
                .completion
                .as_ref()
                .map(|c| c.items.clone())
                .unwrap_or_default(),
            _ => vec![],
        }
    }
    fn choose(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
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
                let value = if i == 0 { String::new() } else { choice };
                if menu == Some(Menu::Levels) {
                    self.level = value
                } else {
                    self.source = value
                }
                self.selection = Selection::default();
            }
            Some(Menu::Context) => match i {
                0 => {
                    let text = self
                        .path()
                        .into_iter()
                        .filter_map(|id| find(self.root()?, id).map(model::label))
                        .collect::<Vec<_>>()
                        .join(" > ");
                    cx.write_to_clipboard(ClipboardItem::new_string(text))
                }
                1 => self.act(Action::Edit(String::new()), w, cx),
                _ => self.refresh(),
            },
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
        } else if self.editor.focus_handle(cx).is_focused(w) {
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
            if self.panel == 1 {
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
    fn pick(&mut self) {
        self.picking = !self.picking;
        self.client.request(
            json!({"cmd":"pick","op":if self.picking{"start"}else{"stop"},"window":self.window}),
        );
    }
    fn clear(&mut self) {
        self.model.logs.clear();
        self.selection = Selection::default();
        self.objects.clear();
        self.errors[1] = None;
    }
    fn evaluate(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let code = self.shared.core.borrow().doc().text().to_string();
        if code.trim().is_empty() {
            return;
        }
        self.errors[1] = None;
        self.log("input", code.clone());
        self.client
            .request(json!({"cmd":"eval","js":code,"node":self.selected}));
        self.history.push(code);
        self.history_at = self.history.len();
        self.set_code("", w, cx)
    }
    pub fn act(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Panel(i) => {
                self.panel = i;
                self.search = false;
                self.menu = None;
                self.filter.clear();
                self.needle.clear();
                self.matches.clear();
                if i == 1 {
                    self.editor.focus_handle(cx).focus(w, cx);
                    self.log_scroll.scroll_to_bottom()
                } else {
                    self.focus.focus(w, cx)
                }
            }
            Action::Side(i) => self.side = i,
            Action::Choose(i) => self.choose(i, w, cx),
            Action::Pin(pin) => self.pin = pin,
            Action::Pick => self.pick(),
            Action::Drawer => {
                if self.panel == 1 {
                    self.panel = 0;
                    self.drawer = false
                }
                self.drawer = !self.drawer;
                if self.drawer {
                    self.editor.focus_handle(cx).focus(w, cx)
                } else {
                    self.focus.focus(w, cx)
                }
            }
            Action::Clear => self.clear(),
            Action::Search => {
                if self.drawer && self.editor.focus_handle(cx).is_focused(w) {
                    self.panel = 1;
                }
                self.search = true;
                self.menu = None;
                let s = if self.panel == 1 {
                    self.filter.clone()
                } else {
                    self.needle.clone()
                };
                self.field(&s, w, cx);
                self.field.update(cx, |f, cx| f.select_all_text(cx))
            }
            Action::Refresh => self.refresh(),
            Action::Reconnect => self.client.reconnect(),
            Action::Menu(menu) => {
                self.cursor = 0;
                self.menu = Some(menu);
                if menu == Menu::Palette {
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
                json!({"cmd":"style-toggle","rule":rule,"index":index,"node":self.selected}),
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
            Action::Object(seq) => {
                if !self.objects.remove(&seq) {
                    self.objects.insert(seq);
                }
            }
            Action::Copy => self.copy(cx),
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
        }
        cx.notify();
    }
    pub fn key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let editor = self.editor.focus_handle(cx).is_focused(w);
        let field = self.field.read(cx).is_focused(w);
        let action = match key {
            "f12" => return true,
            "escape" | "esc" => {
                if let Some(menu) = self.menu.take() {
                    if menu != Menu::Completion {
                        if self.search {
                            let s = if self.panel == 1 {
                                self.filter.clone()
                            } else {
                                self.needle.clone()
                            };
                            self.field(&s, w, cx)
                        } else {
                            self.focus.focus(w, cx)
                        }
                    }
                } else if self.search {
                    self.search = false;
                    self.needle.clear();
                    self.matches.clear();
                    self.filter.clear();
                    self.focus.focus(w, cx)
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
            "ctrl+c" if !editor && !field => Action::Copy,
            "ctrl+1" | "ctrl+2" | "ctrl+3" | "ctrl+4" | "ctrl+5" | "ctrl+6" => {
                Action::Panel((key.as_bytes()[5] - b'1') as usize)
            }
            "enter" if self.menu == Some(Menu::Declaration) => {
                let text = self.field.read(cx).text();
                let Some((property, value)) = text.split_once(':') else {
                    self.errors[0] = Some("Enter property: value".into());
                    cx.notify();
                    return true;
                };
                self.client.request(json!({
                    "cmd": "style-set", "property": property.trim(),
                    "value": value.trim().trim_end_matches(';'), "node": self.selected,
                }));
                self.menu = None;
                self.focus.focus(w, cx);
                cx.notify();
                return true;
            }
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
                    && self.version >= 2
                    && !self.shared.core.borrow().doc().text().is_empty()
                    && (key == "ctrl+space" || self.completion.is_none()) =>
            {
                let core = self.shared.core.borrow();
                self.client.request(json!({"cmd":"complete","node":self.selected,"text":core.doc().text(),"cursor":core.selection().head}));
                return true;
            }
            "up" | "down"
                if editor
                    && !self.history.is_empty()
                    && !self.shared.core.borrow().doc().text().contains('\n') =>
            {
                self.history_at = if key == "up" {
                    self.history_at.saturating_sub(1)
                } else {
                    (self.history_at + 1).min(self.history.len())
                };
                self.set_code(
                    &self
                        .history
                        .get(self.history_at)
                        .cloned()
                        .unwrap_or_default(),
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
