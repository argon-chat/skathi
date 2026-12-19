use super::*;

pub fn path(root: &Tree, id: u32) -> Vec<u32> {
    fn walk(n: &Tree, id: u32, path: &mut Vec<u32>) -> bool {
        path.push(n.id);
        if n.id == id || n.children.iter().flatten().any(|c| walk(c, id, path)) {
            return true;
        }
        path.pop();
        false
    }
    let mut result = vec![];
    walk(root, id, &mut result);
    result
}

pub fn label(n: &Tree) -> String {
    let mut s = if n.tag.is_empty() {
        n.kind.clone()
    } else {
        n.tag.clone()
    };
    if let Some(id) = n.props.get("id") {
        s.push('#');
        s.push_str(id)
    }
    for class in &n.classes {
        s.push('.');
        s.push_str(class)
    }
    s
}
pub fn source(kind: &str) -> &'static str {
    match kind {
        "log" | "info" | "warn" | "error" | "debug" | "trace" => "Console",
        "input" | "result" | "exception" => "Evaluation",
        _ => "Host",
    }
}
impl Inspector {
    pub fn root(&self) -> Option<&Tree> {
        let root = self.model.root.as_ref()?;
        let id = self
            .model
            .windows
            .as_ref()
            .and_then(|ws| ws.windows.iter().find(|win| Some(win.id) == self.window))
            .map_or(0, |win| win.root);
        if id == 0 {
            Some(root)
        } else {
            find(root, id)
        }
    }
    pub fn path(&self) -> Vec<u32> {
        self.root()
            .zip(self.selected)
            .map_or_else(Vec::new, |(root, id)| path(root, id))
    }
    pub fn lines(&self) -> Vec<&LogEntry> {
        self.model
            .logs
            .iter()
            .filter(|l| {
                (self.level.is_empty()
                    || l.kind == self.level
                    || (self.level == "error" && l.kind == "exception"))
                    && (self.source.is_empty() || source(&l.kind) == self.source)
                    && (self.filter.is_empty() || l.text.to_lowercase().contains(&self.filter))
            })
            .collect()
    }
    pub fn state(&self, w: &Window, cx: &App) -> Value {
        let rows: Vec<_> = self
            .rows()
            .into_iter()
            .map(|(node, depth)| {
                json!({
                    "id": node.id, "depth": depth,
                    "label": label(node), "text": node.text,
                    "expanded": self.expanded.contains(&node.id), "truncated": node.truncated
                })
            })
            .collect();
        let popovers: Vec<_> = self.menu.iter().map(|m| format!("{m:?}")).collect();
        json!({
            "panel": PANELS[self.panel], "drawer": self.drawer, "side": SIDES[self.side],
            "window": self.window, "pid": self.model.windows.as_ref().map(|ws|ws.pid),
            "windows": self.model.windows.as_ref().map(|ws|&ws.windows),
            "protocol": self.version, "selected": self.selected, "path": self.path(),
            "rows": rows, "lines": self.lines(), "popovers": popovers, "items": self.choices(cx),
            "search": self.search, "matches": self.matches, "pick": self.picking,
            "theme": if self.theme.dark{"dark"}else{"light"}, "timing": (self.hooks.timing)(),
            "frame": self.frames, "offline": self.offline, "disabled": self.disabled,
            "errors": self.errors, "rules": self.rules, "styles": self.styles,
            "input": self.shared.core.borrow().doc().text(), "field": self.field.read(cx).text(),
            "editorFocused": self.editor.focus_handle(cx).is_focused(w)
        })
    }
    pub fn switch(&mut self, id: u64) {
        if self.window != Some(id) {
            if self.window.is_some() {
                self.client
                    .request(json!({"cmd":"highlight","window":self.window,"clear":true}));
            }
            self.window = Some(id);
            self.selected = None;
            self.pending = None;
            self.expanded.clear();
            self.rules = None;
            self.styles = None;
            if self.version >= 2 {
                self.client.request(
                    json!({"cmd":"windows","window":id,"inspectorPid":std::process::id()}),
                );
            }
            if self.version == 1 {
                self.refresh()
            } else {
                self.reconcile(true)
            }
        }
        self.menu = None;
    }
    pub fn refresh(&mut self) {
        if self.version >= 2 {
            self.client.subscribe(self.depth, self.model.next_log);
        } else if self.version == 1 {
            self.model.requests.clear();
            self.client.snapshot(self.depth, self.window)
        }
    }
    pub fn select(&mut self, id: u32) {
        let Some(root) = self.root() else {
            self.pending = Some(id);
            return;
        };
        let mut ids = path(root, id);
        if ids.is_empty() {
            if self.depth < MAX_DEPTH {
                self.pending = Some(id);
                self.depth = MAX_DEPTH;
                self.refresh()
            } else {
                self.errors[0] = Some(format!("Node {id} is no longer available"))
            }
            return;
        }
        ids.pop();
        self.expanded.extend(ids);
        self.selected = Some(id);
        self.pending = None;
        self.styles = None;
        self.rules = None;
        self.errors[0] = None;
        self.details();
        if let Some(i) = self.rows().iter().position(|(n, _)| n.id == id) {
            self.tree_scroll.scroll_to_item(i)
        }
    }
    fn details(&self) {
        if let Some(node) = self.selected {
            for cmd in ["styles", "rules"] {
                self.client
                    .request(json!({"cmd":cmd,"node":node,"window":self.window,"css":true}))
            }
        }
    }
    fn reconcile(&mut self, reset: bool) {
        if self.root().is_none() {
            self.selected = None;
            self.styles = None;
            self.rules = None;
            if self.model.root.is_some() && self.depth < MAX_DEPTH {
                self.depth = MAX_DEPTH;
                self.refresh()
            }
            return;
        }
        if reset && self.expanded.is_empty() {
            let root = self.root().unwrap();
            let ids: Vec<_> = std::iter::once(root.id)
                .chain(root.children.iter().flatten().map(|n| n.id))
                .collect();
            self.expanded.extend(ids);
        }
        let root = self.root().unwrap();
        let candidate = self
            .pending
            .or(self.selected)
            .filter(|id| find(root, *id).is_some());
        if let Some(id) = candidate {
            if reset || self.pending.is_some() {
                self.select(id)
            }
        } else if self.pending.is_none() || reset {
            let id = root
                .children
                .iter()
                .flatten()
                .find(|n| n.kind == "element")
                .map_or(root.id, |n| n.id);
            self.select(id);
        }
        if !self.needle.is_empty() {
            self.match_nodes(reset)
        }
    }
    pub fn match_nodes(&mut self, jump: bool) {
        let needle = self.needle.to_lowercase();
        let number = needle.trim_start_matches('#').parse::<u32>().ok();
        self.matches = self
            .all_rows()
            .into_iter()
            .filter(|(n, _)| {
                number == Some(n.id)
                    || self.query_hits.contains(&n.id)
                    || label(n).to_lowercase().contains(&needle)
                    || n.text.to_lowercase().contains(&needle)
            })
            .map(|(n, _)| n.id)
            .collect();
        if jump && let Some(id) = self.matches.first() {
            self.select(*id)
        }
    }
    pub fn event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Connected(version) => {
                self.version = version;
                self.offline = None;
                self.disabled = false;
                self.model = Model::default();
                self.expanded.clear();
                self.selected = None;
                self.query_hits.clear();
                self.matches.clear();
                self.errors = Default::default();
                self.objects.clear();
                self.selection = Selection::default();
                self.rules = None;
                self.styles = None;
                (self.hooks.mark)("connected");
                self.refresh();
                if version >= 2 {
                    self.client.request(json!({"cmd":"net","since":0}));
                    if self.window.is_some() {
                        self.client.request(json!({"cmd":"windows","window":self.window,"inspectorPid":std::process::id()}))
                    }
                }
            }
            Event::Offline { disabled, reason } => {
                self.disabled = disabled;
                self.offline = Some(reason);
                self.picking = false;
                self.menu = None
            }
            Event::Push(data) => {
                let stream = data["event"].as_str().unwrap_or_default().to_owned();
                if stream == "pick" {
                    if data["selected"] == true {
                        if let Some(window) = data["window"].as_u64() {
                            self.switch(window)
                        }
                        self.panel = 0;
                        if let Some(node) = data["node"]["id"].as_u64() {
                            self.select(node as u32)
                        }
                    }
                    self.picking = data["active"] == true;
                } else {
                    self.ingest(&stream, data)
                }
                if matches!(stream.as_str(), "net" | "perf") {
                    return;
                }
            }
            Event::Reply { request, result } => {
                let cmd = request["cmd"].as_str().unwrap_or_default();
                if request["window"].is_number() && request["window"].as_u64() != self.window {
                    return;
                }
                if matches!(cmd, "rules" | "styles" | "complete")
                    && request["node"].as_u64() != self.selected.map(u64::from)
                {
                    return;
                }
                match result {
                    Err(e) => {
                        if cmd == "pick" {
                            self.picking = false
                        }
                        if !matches!(cmd, "query" | "highlight") {
                            self.errors[usize::from(matches!(cmd, "eval" | "complete"))] = Some(e)
                        }
                    }
                    Ok(data) => match cmd {
                        "tree" => {
                            if request["node"].is_number() {
                                if request["seq"].as_u64() == self.model.seq
                                    && let Ok(row) = serde_json::from_value(data)
                                {
                                    self.model.subtree(row)
                                }
                            } else {
                                self.ingest("tree", json!({"event":"tree","seq":0,"root":data}))
                            }
                        }
                        "rules" => self.rules = serde_json::from_value(data).ok(),
                        "styles" => self.styles = serde_json::from_value(data).ok(),
                        "style-toggle" | "style-set" => self.details(),
                        "query"
                            if request["selector"] == self.needle && !self.needle.is_empty() =>
                        {
                            self.query_hits =
                                serde_json::from_value(data["ids"].clone()).unwrap_or_default();
                            self.match_nodes(true)
                        }
                        "eval" => {
                            if let Some(e) = data["exception"].as_str() {
                                self.log(
                                    "exception",
                                    format!("{e}\n{}", data["stack"].as_str().unwrap_or_default()),
                                )
                            } else {
                                self.log(
                                    "result",
                                    if data["type"] == "undefined" {
                                        "undefined".into()
                                    } else {
                                        data["value"].to_string()
                                    },
                                )
                            }
                        }
                        "complete"
                            if request["text"] == self.shared.core.borrow().doc().text()
                                && request["cursor"]
                                    == self.shared.core.borrow().selection().head =>
                        {
                            self.completion = serde_json::from_value(data).ok();
                            if self
                                .completion
                                .as_ref()
                                .is_some_and(|c| !c.items.is_empty())
                            {
                                self.menu = Some(Menu::Completion);
                                self.cursor = 0;
                            }
                        }
                        "windows" | "logs" | "net" | "perf" => self.ingest(cmd, data),
                        _ => {}
                    },
                }
            }
        }
        cx.notify();
    }
    fn ingest(&mut self, stream: &str, data: Value) {
        let changed = stream == "tree-diff"
            && data["changed"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|n| n["id"].as_u64() == self.selected.map(u64::from))
            });
        let update = match self.model.ingest(stream, data) {
            Ok(update) => update,
            Err(e) => {
                self.errors[0] = Some(e.to_string());
                return;
            }
        };
        match update {
            Update::Reset => {
                if self.model.root.is_some() {
                    (self.hooks.mark)("treeReceived")
                }
                self.reconcile(true)
            }
            Update::Changed(removed) => {
                for id in removed {
                    self.expanded.remove(&id);
                    if Some(id) == self.selected {
                        self.selected = None;
                        self.rules = None;
                        self.styles = None
                    }
                }
                self.reconcile(false);
                if changed {
                    self.details()
                }
            }
            Update::Restyled => self.details(),
            Update::Refetch => {
                self.selected = None;
                self.styles = None;
                self.rules = None;
                self.expanded.clear();
                self.refresh();
                self.client.request(json!({"cmd":"net","since":0}));
            }
            Update::None if stream == "windows" => {
                let ws = &self.model.windows.as_ref().unwrap().windows;
                if !ws.iter().any(|win| Some(win.id) == self.window) {
                    if let Some(main) = ws.first() {
                        self.switch(main.id)
                    }
                } else if self.selected.is_none() || self.path().is_empty() {
                    self.reconcile(true)
                }
            }
            Update::None if stream == "logs" => {
                if self.selection.anchor.is_none() {
                    self.log_scroll.scroll_to_bottom()
                }
            }
            _ => {}
        }
    }
    pub fn log(&mut self, kind: &str, text: String) {
        self.model.log(LogEntry {
            seq: self.local_seq,
            kind: kind.into(),
            at: 0,
            styles: None,
            text,
        });
        self.local_seq -= 1;
        self.log_scroll.scroll_to_bottom();
    }
}
