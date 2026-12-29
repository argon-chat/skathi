use super::*;
use crate::settings::OVERLAYS;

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
    let mut s = if n.kind == "text" {
        "#text".into()
    } else if n.kind == "anchor" {
        "#comment".into()
    } else if n.tag.is_empty() {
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
fn stream_panel(cmd: &str) -> usize {
    match cmd {
        "eval" | "complete" | "logs" => 1,
        "net" => 2,
        "perf" => 3,
        "debug" => sources::SOURCES,
        _ => 0,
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
    /// The element whose styles the side pane shows: the selection, or a text or comment node's parent.
    pub fn style_node(&self) -> Option<u32> {
        let root = self.root()?;
        let selected = self.selected?;
        let path = path(root, selected);
        path.into_iter()
            .rev()
            .find(|id| find(root, *id).is_some_and(|n| n.kind == "element"))
            .or(Some(selected))
    }
    pub fn selected_node(&self) -> Option<&Tree> {
        find(self.root()?, self.selected?)
    }
    pub fn state(&self, w: &Window, cx: &App) -> Value {
        let rows: Vec<_> = self
            .rows()
            .into_iter()
            .map(|(node, depth)| {
                json!({
                    "id": node.id, "depth": depth, "kind": node.kind,
                    "label": label(node), "text": node.text,
                    "expanded": self.expanded.contains(&node.id), "truncated": node.truncated
                })
            })
            .collect();
        let popovers: Vec<_> = self.menu.iter().map(|m| format!("{m:?}")).collect();
        let styles = self
            .scrolls
            .find(panels::SIDE_AREAS[self.side])
            .unwrap_or_default();
        let style_heights: Vec<_> = (0..styles.children_count())
            .filter_map(|i| styles.bounds_for_item(i))
            .map(|bounds| f32::from(bounds.size.height))
            .collect();
        let mut state = json!({
            "tools":self.tools.state(), "source":self.source, "objects":self.objects,
            "network":self.network_rows().iter().map(|r|r.seq).collect::<Vec<_>>(),
            "samples":self.model.perf.len(),
            "perf": {
                "live": self.timeline.live, "frames": self.timeline.frames.len(),
                "spans": self.timeline.spans.len(), "loading": self.timeline.loading,
                "view": self.timeline.view.map(|(a, b)| [a, b]), "tab": self.timeline.tab,
            },
            "recording": self.recording_state(),
            "panel": PANELS[self.panel], "drawer": self.drawer, "side": SIDES[self.side],
            "window": self.window, "pid": self.model.windows.as_ref().map(|ws|ws.pid),
            "windows": self.model.windows.as_ref().map(|ws|&ws.windows),
            "protocol": self.version, "selected": self.selected, "path": self.path(),
            "rows": rows, "lines": self.lines(), "popovers": popovers, "items": self.choices(cx),
            "search": self.search, "matches": self.matches, "pick": self.picking,
            "theme": if self.theme.dark{"dark"}else{"light"}, "timing": (self.hooks.timing)(),
            "frame": self.frames, "offline": self.offline, "disabled": self.disabled,
            "errors": self.errors, "rules": self.rules, "styles": self.styles,
            "styleHeights": style_heights,
            "components": self.components_state(), "issues": self.issues_state(),
            "edit": self.edit_state(), "emulation": self.tools.get("emulate"),
            "settings": {
                "open": self.settings_open, "internal": self.settings.internal,
                "awake": self.settings.awake, "awakeHolds": self.tools.get("awake")["holds"],
            },
            "input": self.shared.core.borrow().doc().text(), "field": self.field.read(cx).text(),
            "editorFocused": self.editor.focus_handle(cx).is_focused(w)
        });
        state["confirm"] = self.confirm_state();
        state["rendering"] = self.tools.get("rendering").clone();
        state["heap"] = self.heap_state();
        state["scroll"] = self.scrolls.state();
        state["selection"] = self.selected_text().into();
        state["console"] = self.logs_state();
        state["traffic"] = self.traffic_state();
        state["sources"] = self.sources_state();
        state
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
                self.reconcile(true);
                self.move_overlays()
            }
        }
        self.close_menu();
    }
    /// For what the app did: the box at a line of code keeps what a person typed.
    fn close_menu(&mut self) {
        if self.breakpoint_prompt().is_none() {
            self.menu = None
        }
    }
    fn confirm_state(&self) -> Value {
        match &self.tools.confirm {
            Some(c) if self.menu == Some(Menu::Confirm) => {
                json!({"title": c.title, "request": c.req, "may": self.may(c)})
            }
            _ => Value::Null,
        }
    }
    pub fn has(&self, feature: &str) -> bool {
        self.target.has(feature)
    }
    pub fn mini_aot(&self) -> bool {
        self.has(sk_devtools_proto::MINI_AOT)
    }
    /// The overlays are on the inspected window, one at a time.
    fn move_overlays(&mut self) {
        let on = OVERLAYS.map(|(name, ..)| (name, self.tools.get("rendering")[name] == true));
        if on.iter().any(|(_, on)| *on) {
            let mut req = json!({"cmd":"rendering"});
            for (name, on) in on {
                req[name] = on.into()
            }
            self.send_tool(req)
        }
        if self.settings_open {
            self.send_tool(json!({"cmd":"emulate"}))
        }
    }
    pub fn refresh(&mut self) {
        if self.version >= 2 {
            self.client
                .subscribe(self.depth, self.model.next_log, self.debugs());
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
            self.scrolls
                .item(TREE, &format!("{:?}", self.window))
                .scroll_to_item(i)
        }
    }
    pub fn details(&self) {
        if let Some(node) = self.style_node() {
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
        let (event, blameless) = match event {
            Event::Reply { request, result } => match self.withheld(&request, result) {
                Some((result, blameless)) => (Event::Reply { request, result }, blameless),
                None => return cx.notify(),
            },
            event => (event, false),
        };
        let errors = blameless.then(|| self.errors.clone());
        self.handle(event, cx);
        if let Some(errors) = errors {
            self.errors = errors
        }
    }
    fn handle(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Connected(target) => {
                let version = target.version;
                self.version = version;
                self.target = target;
                self.offline = None;
                self.disabled = false;
                let kept = std::mem::take(&mut self.model);
                self.connect_logs(kept);
                let prompt = self.tools.prompt.take();
                self.tools = Tools {
                    prompt,
                    ..Default::default()
                };
                self.traffic.disconnected();
                self.source.clear();
                self.load_panel();
                self.expanded.clear();
                self.selected = None;
                self.query_hits.clear();
                self.matches.clear();
                self.errors = Default::default();
                self.heap_reset();
                self.objects.clear();
                self.selection = Selection::default();
                self.rules = None;
                self.styles = None;
                (self.hooks.mark)("connected");
                self.refresh();
                self.sources_connected(cx);
                if version >= 2 {
                    self.client.request(json!({"cmd":"net","since":0}));
                    if self.settings.awake {
                        self.sync_awake()
                    }
                    if self.window.is_some() {
                        self.client.request(json!({"cmd":"windows","window":self.window,"inspectorPid":std::process::id()}))
                    }
                    self.comps = Default::default();
                    self.issues = Default::default();
                    self.edit.forced.clear();
                    self.edit.undo.clear();
                    self.issues_refresh();
                }
            }
            Event::Offline { disabled, reason } => {
                self.disabled = disabled;
                self.offline = Some(reason);
                self.picking = false;
                self.close_menu();
                self.save_interrupted();
                self.sources_offline();
                self.heap_reset()
            }
            Event::Push(data) => {
                let stream = data["event"].as_str().unwrap_or_default().to_owned();
                if stream == "components" {
                    if self.panel == crate::components::COMPONENTS {
                        self.components_refresh();
                    }
                    return;
                }
                if stream == "debug" {
                    self.debug_event(data, cx);
                    cx.notify();
                    return;
                }
                if stream == "issues" {
                    self.issues_refresh();
                    cx.notify();
                    return;
                }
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
                    if stream == "perf" {
                        self.sample(&data)
                    }
                    self.ingest(&stream, data)
                }
                // An app without the push for messages tells of them only by drawing.
                if stream == "net" || stream == "perf" {
                    self.poll_frames()
                }
                if stream == "perf" {
                    if let Some(start) = self.tools.lease
                        && start.elapsed().as_secs() >= 4
                    {
                        self.client.request(json!({"cmd":"capture-heartbeat"}));
                        self.tools.lease = Some(std::time::Instant::now())
                    }
                    if self.panel != 3 {
                        return;
                    }
                    if self.tools.get("trace")["recording"] == true && !self.tools.waiting {
                        self.trace_frames();
                    }
                }
                if stream == "net" && self.panel != 2 {
                    return;
                }
            }
            Event::Reply { request, result } => {
                let cmd = request["cmd"].as_str().unwrap_or_default();
                if cmd == "debug" {
                    self.debug_reply(&request, result, cx);
                    cx.notify();
                    return;
                }
                if cmd == "stack" {
                    if let Ok(data) = result {
                        self.stack_reply(&request, data);
                        cx.notify()
                    }
                    return;
                }
                if cmd == "net_frames" {
                    if self.frames_reply(&request, result) {
                        cx.notify()
                    }
                    return;
                }
                if cmd != "screenshot"
                    && request["window"].is_number()
                    && request["window"].as_u64() != self.window
                {
                    return;
                }
                if matches!(cmd, "rules" | "styles")
                    && request["node"].as_u64() != self.style_node().map(u64::from)
                {
                    return;
                }
                if cmd == "complete" && request["node"].as_u64() != self.selected.map(u64::from) {
                    return;
                }
                if request["save"].is_number() {
                    self.save_reply(&request, result, cx);
                    cx.notify();
                    return;
                }
                if cmd == "heap" {
                    self.heap_reply(&request, result, cx);
                    cx.notify();
                    return;
                }
                if cmd == "dom-edit" {
                    match &result {
                        Ok(data) => {
                            self.errors[0] = None;
                            self.dom_edit_reply(&request, data, cx)
                        }
                        Err(e) => self.errors[0] = Some(sentence(&e.message)),
                    }
                    cx.notify();
                    return;
                }
                if self.tool_reply(&request, &result) {
                    cx.notify();
                    return;
                }
                match result {
                    Err(e) => {
                        if cmd == "pick" {
                            self.picking = false
                        }
                        if !matches!(cmd, "query" | "highlight") && !e.unavailable {
                            self.errors[stream_panel(cmd)] = Some(sentence(&e.message))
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
                        "eval" if request["silent"] == true => {}
                        "eval" => {
                            self.read_frame(cx);
                            let selected = std::mem::replace(
                                &mut self.source,
                                request["source"].as_str().unwrap_or("main").to_owned(),
                            );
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
                            self.source = selected;
                        }
                        "complete"
                            if self.completing
                                && self.menu.is_none()
                                && (self.drawer || self.panel == 1)
                                && request["text"] == self.shared.core.borrow().doc().text()
                                && request["cursor"]
                                    == self.shared.core.borrow().selection().head =>
                        {
                            self.completing = false;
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
                        "awake" => {
                            self.tools.data.insert("awake".into(), data);
                        }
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
                    .any(|n| n["id"].as_u64() == self.style_node().map(u64::from))
            });
        let since = self.model.next_log;
        let update = match self.model.ingest(stream, data) {
            Ok(update) => update,
            Err(e) => {
                self.errors[stream_panel(stream)] =
                    Some(sentence(&format!("{e}; refresh the panel")));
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
                self.logged(since..self.model.next_log);
                self.stick_logs()
            }
            _ => {}
        }
    }
    pub fn log(&mut self, kind: &str, text: String) {
        let seq = self.next_local();
        self.model.log(LogEntry {
            seq,
            time: logs::now(),
            objects: Some(
                if kind == "result" && (text.starts_with('{') || text.starts_with('[')) {
                    vec![0]
                } else {
                    vec![]
                },
            ),
            source: if self.source.is_empty() {
                "main".into()
            } else {
                self.source.clone()
            },
            kind: kind.into(),
            text,
            ..Default::default()
        });
        self.logged(seq..seq + 1);
        if kind == "input" {
            self.scrolls.get(LOGS).scroll_to_bottom()
        } else {
            self.stick_logs()
        }
    }
}

pub fn active(
    rule: &sk_devtools_proto::reply::Rule,
    styles: Option<&Styles>,
    forced: &[String],
) -> bool {
    rule.state == "base"
        || (rule.state == "hover" && !rule.ancestor_state && styles.is_some_and(|s| s.hovered))
        || (!rule.ancestor_state && forced.contains(&rule.state))
}

pub fn winners(rules: &Rules, styles: Option<&Styles>, forced: &[String]) -> HashSet<(u32, usize)> {
    let mut slots = BTreeMap::new();
    for (order, pseudo, layer, decls) in rules
        .rules
        .iter()
        .filter(|r| active(r, styles, forced))
        .map(|r| {
            (
                r.order,
                r.pseudo.as_deref(),
                r.layer.as_deref(),
                &r.declarations,
            )
        })
        .chain(styles.map(|s| (u32::MAX, None, None, &s.inline)))
    {
        for (i, d) in decls.iter().enumerate().filter(|(_, d)| !d.disabled) {
            let mut names = vec![d.property.clone()];
            match d.property.as_str() {
                "padding" | "margin" | "border-width" | "border-color" | "border-style"
                | "inset" => {
                    names = ["top", "right", "bottom", "left"]
                        .map(|edge| match d.property.split_once('-') {
                            Some((name, suffix)) => format!("{name}-{edge}-{suffix}"),
                            None if d.property == "inset" => edge.into(),
                            None => format!("{}-{edge}", d.property),
                        })
                        .to_vec()
                }
                "background" => names.push("background-color".into()),
                "gap" => names = vec!["row-gap".into(), "column-gap".into()],
                _ => {}
            }
            for name in names {
                let slot = slots
                    .entry((pseudo, name))
                    .or_insert((false, layer, (order, i)));
                // For important declarations the first layer wins, then inline important.
                if !slot.0 || (d.important && (order == u32::MAX || slot.1 == layer)) {
                    *slot = (d.important, layer, (order, i))
                }
            }
        }
    }
    slots.into_values().map(|(_, _, key)| key).collect()
}
