use super::*;
use sk_devtools_client::storage;

fn plain(v: &Value) -> Option<Value> {
    if v["truncated"] == true {
        return None;
    }
    let preview = v["preview"].as_str()?;
    match v["type"].as_str()? {
        "String" => Some(preview.into()),
        "Null" | "Boolean" | "Number" => serde_json::from_str(preview).ok(),
        "Object" => array(&v["children"])
            .iter()
            .map(|c| Some((text(&c["name"]), plain(&c["value"])?)))
            .collect::<Option<serde_json::Map<_, _>>>()
            .map(Value::Object),
        "Array" => {
            let mut values = vec![];
            for c in array(&v["children"]) {
                if text(&c["name"]) != values.len().to_string() {
                    return None;
                }
                values.push(plain(&c["value"])?)
            }
            (values.len() as u64 == v["size"].as_u64()?).then_some(Value::Array(values))
        }
        _ => None,
    }
}
fn flat(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::Array(a) if a.iter().all(|x| !x.is_object() && !x.is_array()) => {
            Some(a.iter().map(text).collect::<Vec<_>>().join(", "))
        }
        Value::Array(a) => Some(format!("{} items", a.len())),
        Value::Object(o) => Some(
            o.iter()
                .filter(|(_, x)| !x.is_object() && !x.is_array())
                .map(|(k, x)| format!("{k} {}", text(x)))
                .collect::<Vec<_>>()
                .join(" · "),
        ),
        _ => Some(text(v)),
    }
}
const NAV_ICONS: &[Icon] = &[
    Icon::Drive,
    Icon::Clock,
    Icon::Database,
    Icon::Window,
    Icon::Layers,
    Icon::Shield,
    Icon::Battery,
    Icon::Monitor,
    Icon::Message,
    Icon::Sparkles,
    Icon::Cube,
];

/// A primary key as `idb-edit` takes it; `None` when its preview does not hold all of it.
pub fn key_json(v: &Value) -> Option<Value> {
    let preview = v["preview"].as_str()?;
    if v["truncated"] == true {
        return None;
    }
    match v["type"].as_str()? {
        "Date" => {
            let ms = preview.strip_prefix("Date(")?.strip_suffix(')')?;
            Some(json!({"date": ms.parse::<f64>().ok()?}))
        }
        "Binary" => Some(json!({"binary": preview})),
        "Array" => array(&v["children"])
            .iter()
            .map(|c| key_json(&c["value"]))
            .collect(),
        _ => plain(v),
    }
}

impl Inspector {
    pub fn record_menu(&self, db: &str, store: &str, record: &Value) -> Vec<(String, Action)> {
        let value = plain(&record["value"]);
        let mut menu = vec![];
        let key = key_json(&record["primaryKey"]);
        let req = |op: &str, key: &Value| json!({"cmd":"idb-edit","op":op,"database":db,"store":store,"key":key.to_string()});
        if let Some(v) = &value {
            if let Some(key) = &key {
                menu.push((
                    "Edit JSON".to_owned(),
                    Action::Prompt("Replace JSON value", req("set", key), v.to_string()),
                ));
            }
            menu.push(("Copy JSON".to_owned(), Action::CopyText(v.to_string())));
        }
        if let Some(key) = &key {
            menu.push((
                "Delete…".to_owned(),
                Action::Confirm(Confirm {
                    title: "Delete record".into(),
                    body: format!("Deletes record {key} from “{store}”. This cannot be undone."),
                    button: "Delete",
                    req: req("remove", key),
                }),
            ));
        }
        menu
    }
    fn clear_store(&self, db: &str, store: &str) -> Action {
        Action::Confirm(Confirm {
            title: "Clear object store".into(),
            body: if self.has("clear-data") {
                format!("Deletes every record of “{store}” in “{db}”. This cannot be undone.")
            } else {
                "Unavailable: this app runs a Skathi that cannot clear a store from here.".into()
            },
            button: "Clear",
            req: json!({"cmd":"idb-edit","op":"clear","database":db,"store":store}),
        })
    }
    fn delete_database(&self, db: &str) -> Action {
        Action::Confirm(Confirm {
            title: "Delete database".into(),
            body: if self.has("clear-data") {
                format!("Deletes “{db}” with all its object stores. This cannot be undone.")
            } else {
                "Unavailable: this app runs a Skathi that cannot delete a database from here."
                    .into()
            },
            button: "Delete",
            req: json!({"cmd":"idb-edit","op":"delete","database":db}),
        })
    }
    fn table_row(
        &self,
        id: SharedString,
        menu: Vec<(String, Action)>,
        edit: Option<Action>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        row()
            .id(id)
            .min_h(px(26.))
            .px_3()
            .gap_3()
            .border_b_1()
            .border_color(t.border.opacity(0.6))
            .hover(move |s| s.bg(t.hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    if e.click_count == 2
                        && let Some(action) = edit.clone()
                    {
                        v.act(action, w, cx)
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    v.mouse = (f32::from(e.position.x), f32::from(e.position.y));
                    v.act(Action::RowMenu(menu.clone()), w, cx)
                }),
            )
    }
    fn table_header(&self, cells: &[(&str, f32)]) -> Div {
        let t = self.theme;
        let mut head = row()
            .h(px(26.))
            .px_3()
            .gap_3()
            .bg(t.bar)
            .border_b_1()
            .border_color(t.border)
            .text_size(px(11.))
            .text_color(t.muted);
        for (name, width) in cells {
            head = head.child(if *width > 0. {
                div().w(px(*width)).flex_none().child(name.to_string())
            } else {
                div().flex_1().child(name.to_string())
            });
        }
        head
    }
    pub fn application(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let section = self.tools.section;
        let mut nav = column()
            .id("app-nav")
            .overflow_y_scroll()
            .track_scroll(&self.scrolls.get("app-nav"))
            .w(px(196.))
            .h_full()
            .bg(t.bar)
            .border_r_1()
            .border_color(t.border)
            .p_1();
        for (i, label) in SECTIONS.iter().enumerate() {
            if let Some(title) = match i {
                0 => Some("Storage"),
                3 => Some("Runtime"),
                7 => Some("Emulation & rendering"),
                _ => None,
            } {
                nav = nav.child(
                    div()
                        .px_2()
                        .pt_3()
                        .pb_1()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.subtle)
                        .child(title),
                )
            }
            let selected = i == section;
            nav = nav.child(
                self.clickable(
                    SharedString::from(format!("section-{label}")),
                    Action::Section(i),
                    cx,
                )
                .aria_label(*label)
                .h(px(28.))
                .px_2()
                .gap_2()
                .text_color(if selected { t.text } else { t.muted })
                .when(selected, |b| b.bg(t.selected))
                .hover(move |s| {
                    s.bg(if selected { t.selected } else { t.hover })
                        .text_color(t.text)
                })
                .child(icon(NAV_ICONS[i]).size(px(14.)).text_color(if selected {
                    t.accent
                } else {
                    t.subtle
                }))
                .child(*label),
            )
        }
        let mut content = div();
        let data = |k: &str| self.tools.get(k);
        let mut bar = self
            .toolbar()
            .child(
                div()
                    .pl_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child(SECTIONS[section]),
            )
            .child(div().flex_1());
        let mut empty: Option<(Icon, &str, &str)> = None;
        let key = [
            "local",
            "session",
            "indexeddb",
            "windows",
            "isolates",
            "permissions",
            "power",
            "media",
            "dialog",
            "effects",
            "shaders",
        ][section];
        let off = match (section, data(key)["unavailable"].as_str()) {
            (8, Some(_)) => Some((
                Icon::Message,
                "Scripted dialogs are off",
                "File pickers, message boxes and permission prompts are real system dialogs that only the person using the app can answer. Start the app with SK_DIALOGS=scripted and they wait here instead, for you or a test to answer.",
            )),
            (_, Some(message)) => Some((Icon::Info, "Not available in this app", message)),
            (2, None) if data(key)["available"] == false => Some((
                Icon::Database,
                "IndexedDB is off in this build",
                "Build the host with the indexeddb feature to store and inspect databases.",
            )),
            _ => None,
        };
        if let Some(off) = off {
            empty = Some(off)
        } else {
            if section < 2 || section == 2 && self.tools.database.is_empty() {
                bar = bar.child(self.labeled(
                    Icon::Trash,
                    "Clear site data…",
                    Action::ClearSiteData,
                    cx,
                ))
            }
            match section {
                0 | 1 => {
                    let area = if section == 0 { "local" } else { "session" };
                    let entries = array(&data(area)["entries"]);
                    bar = bar.child(self.labeled(
                        Icon::Plus,
                        "Add entry",
                        Action::Prompt(
                            "New storage key",
                            json!({"cmd":"new-key","area":area}),
                            String::new(),
                        ),
                        cx,
                    ));
                    if entries.is_empty() {
                        empty = Some((
                            Icon::Drive,
                            "Storage is empty",
                            "Add an entry, or save a value in the app and refresh.",
                        ))
                    } else {
                        content = content.child(self.table_header(&[("Key", 240.), ("Value", 0.)]));
                    }
                    for (i, e) in entries.iter().enumerate() {
                        let key = text(&e["key"]);
                        let value = text(&e["value"]);
                        let edit = Action::Prompt(
                            "Edit value",
                            storage(area, &key, Some("")),
                            value.clone(),
                        );
                        let menu = vec![
                            ("Edit value".to_owned(), edit.clone()),
                            ("Copy value".to_owned(), Action::CopyText(value.clone())),
                            ("Copy key".to_owned(), Action::CopyText(key.clone())),
                            ("Delete".to_owned(), Action::Send(storage(area, &key, None))),
                        ];
                        content = content.child(
                            self.tip(
                                self.table_row(
                                    SharedString::from(format!("entry-{i}")),
                                    menu,
                                    Some(edit),
                                    cx,
                                )
                                .child(
                                    div()
                                        .w(px(240.))
                                        .flex_none()
                                        .truncate()
                                        .child(self.selectable(key)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(t.mono)
                                        .text_size(px(11.))
                                        .text_color(t.muted)
                                        .child(self.selectable(value)),
                                ),
                                "Double-click to edit · right-click for more",
                            ),
                        )
                    }
                }
                2 => {
                    let db = &self.tools.database;
                    let store = &self.tools.store;
                    let list = data("indexeddb");
                    if db.is_empty() {
                        if array(&list["databases"]).is_empty() {
                            empty = Some((
                                Icon::Database,
                                "No databases",
                                "The app has not opened an IndexedDB database yet.",
                            ));
                        } else {
                            content = content
                                .child(self.table_header(&[("Database", 0.), ("Version", 96.)]));
                        }
                        for entry in array(&list["databases"]) {
                            let open = Action::Send(
                                json!({"cmd":"indexeddb","op":"schema","database":entry["name"]}),
                            );
                            content = content.child(
                                self.table_row(
                                    SharedString::from(format!("db-{}", text(&entry["name"]))),
                                    vec![
                                        ("Open".into(), open.clone()),
                                        (
                                            "Delete database…".into(),
                                            self.delete_database(&text(&entry["name"])),
                                        ),
                                    ],
                                    Some(open.clone()),
                                    cx,
                                )
                                .cursor_pointer()
                                .on_click(
                                    cx.listener(move |v, _, w, cx| v.act(open.clone(), w, cx)),
                                )
                                .child(
                                    row()
                                        .flex_1()
                                        .gap_2()
                                        .child(
                                            icon(Icon::Database).size(px(14.)).text_color(t.subtle),
                                        )
                                        .child(self.selectable(text(&entry["name"])).on_button()),
                                )
                                .child(
                                    div().w(px(96.)).flex_none().text_color(t.muted).child(
                                        self.selectable(text(&entry["version"])).on_button(),
                                    ),
                                ),
                            )
                        }
                        if let Some(backend) = list["backend"].as_str() {
                            bar = bar.child(div().text_color(t.subtle).child(backend.to_owned()));
                        }
                    } else if store.is_empty() {
                        bar = bar
                            .child(self.labeled(
                                Icon::ChevronLeft,
                                "All databases",
                                Action::Escape,
                                cx,
                            ))
                            .child(self.labeled(
                                Icon::Trash,
                                "Delete database…",
                                self.delete_database(db),
                                cx,
                            ));
                        content = content.child(self.table_header(&[
                            ("Object store", 0.),
                            ("Records", 96.),
                            ("Key path", 160.),
                            ("Indexes", 160.),
                        ]));
                        for s in array(&data("schema")["stores"]) {
                            let open = Action::Send(
                                json!({"cmd":"indexeddb","op":"records","database":db,"store":s["name"]}),
                            );
                            let indexes = array(&s["indexes"])
                                .iter()
                                .map(|i| text(&i["name"]))
                                .collect::<Vec<_>>()
                                .join(", ");
                            content = content.child(
                                self.table_row(
                                    SharedString::from(format!("store-{}", text(&s["name"]))),
                                    vec![
                                        ("Open".into(), open.clone()),
                                        (
                                            "Clear store…".into(),
                                            self.clear_store(db, &text(&s["name"])),
                                        ),
                                    ],
                                    Some(open.clone()),
                                    cx,
                                )
                                .cursor_pointer()
                                .on_click(
                                    cx.listener(move |v, _, w, cx| v.act(open.clone(), w, cx)),
                                )
                                .child(
                                    row()
                                        .flex_1()
                                        .gap_2()
                                        .child(
                                            icon(Icon::Layers).size(px(14.)).text_color(t.subtle),
                                        )
                                        .child(self.selectable(text(&s["name"])).on_button()),
                                )
                                .child(
                                    div()
                                        .w(px(96.))
                                        .flex_none()
                                        .text_color(t.muted)
                                        .child(self.selectable(text(&s["count"])).on_button()),
                                )
                                .child(
                                    div()
                                        .w(px(160.))
                                        .flex_none()
                                        .truncate()
                                        .font_family(t.mono)
                                        .text_size(px(11.))
                                        .child(format!(
                                            "{}{}",
                                            text(&s["keyPath"]),
                                            if s["autoIncrement"] == true {
                                                " · auto"
                                            } else {
                                                ""
                                            }
                                        )),
                                )
                                .child(
                                    div()
                                        .w(px(160.))
                                        .flex_none()
                                        .truncate()
                                        .text_color(t.muted)
                                        .child(if indexes.is_empty() {
                                            "—".into()
                                        } else {
                                            indexes
                                        }),
                                ),
                            )
                        }
                    } else {
                        bar = bar
                            .child(self.labeled(Icon::ChevronLeft, db, Action::Escape, cx))
                            .child(self.labeled(
                                Icon::Trash,
                                "Clear store…",
                                self.clear_store(db, store),
                                cx,
                            ));
                        let page = data("records");
                        content = content.child(self.table_header(&[("Key", 200.), ("Value", 0.)]));
                        for (i, r) in array(&page["records"]).iter().enumerate() {
                            let key = &r["primaryKey"];
                            let value = plain(&r["value"]);
                            let menu = self.record_menu(db, store, r);
                            let edit = menu
                                .iter()
                                .find(|(_, action)| matches!(action, Action::Prompt(..)))
                                .map(|(_, action)| action.clone());
                            content = content.child(
                                self.table_row(
                                    SharedString::from(format!("record-{i}")),
                                    menu,
                                    edit,
                                    cx,
                                )
                                .items_start()
                                .py_1()
                                .child(
                                    div()
                                        .w(px(200.))
                                        .flex_none()
                                        .truncate()
                                        .font_family(t.mono)
                                        .text_size(px(11.))
                                        .child(self.selectable(text(&key["preview"]))),
                                )
                                .child(
                                    div().flex_1().min_w_0().child(self.object(
                                        format!("record/{db}/{store}/{i}"),
                                        "",
                                        value.as_ref().unwrap_or(&r["value"]),
                                        cx,
                                    )),
                                ),
                            )
                        }
                        if page["hasMore"] == true {
                            content = content.child(row().p_2().child(self.button(
                            "Load more",
                            Action::Send(json!({"cmd":"indexeddb","op":"records","database":db,"store":store,"after":page["nextCursor"]})),
                            cx,
                        )))
                        }
                    }
                }
                3 => {
                    content = content.child(self.table_header(&[
                        ("Window", 0.),
                        ("Kind", 120.),
                        ("Viewport", 120.),
                        ("", 32.),
                    ]));
                    for win in self.model.windows.iter().flat_map(|w| &w.windows) {
                        content = content.child(
                            row()
                                .min_h(px(28.))
                                .px_3()
                                .gap_3()
                                .border_b_1()
                                .border_color(t.border.opacity(0.6))
                                .child(
                                    row()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_2()
                                        .child(
                                            icon(Icon::Window).size(px(14.)).text_color(t.subtle),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .child(self.selectable(win.title.clone())),
                                        ),
                                )
                                .child(
                                    div()
                                        .w(px(120.))
                                        .flex_none()
                                        .text_color(t.muted)
                                        .child(self.selectable(win.kind.clone())),
                                )
                                .child(
                                    div()
                                        .w(px(120.))
                                        .flex_none()
                                        .font_family(t.mono)
                                        .text_size(px(11.))
                                        .child(self.selectable(format!(
                                            "{} × {}",
                                            win.viewport.w, win.viewport.h
                                        ))),
                                )
                                .child(self.tip(
                                    self.icon_button(
                                        Icon::Camera,
                                        "Screenshot",
                                        Action::Send(json!({"cmd":"screenshot","window":win.id})),
                                        cx,
                                    ),
                                    "Take a screenshot",
                                )),
                        )
                    }
                    if let Some(path) = data("screenshot")["path"].as_str() {
                        content = content.child(self.pair("Saved to", path.to_owned())).child(
                            div().p_3().child(
                                gpui::img(PathBuf::from(path))
                                    .w_full()
                                    .h(px(360.))
                                    .rounded(px(4.))
                                    .object_fit(gpui::ObjectFit::Contain),
                            ),
                        )
                    }
                }
                4 => {
                    let sources = array(data("sources"));
                    let isolates = array(data("isolates"));
                    if self.mini_aot() {
                        content = content.child(self.note(sk_devtools_proto::MINI_NO_ISOLATES));
                    }
                    if sources.is_empty() && isolates.is_empty() {
                        empty = Some((
                            Icon::Layers,
                            "No workers or isolates",
                            "Workers and isolates the app starts are listed here.",
                        ));
                    }
                    if !sources.is_empty() {
                        content = content
                            .child(self.heading("Console sources"))
                            .child(self.table_header(&[("Source", 0.), ("", 140.)]));
                        for s in sources {
                            let name = text(s);
                            content = content.child(
                                row()
                                    .min_h(px(28.))
                                    .px_3()
                                    .gap_3()
                                    .border_b_1()
                                    .border_color(t.border.opacity(0.6))
                                    .child(
                                        div()
                                            .flex_1()
                                            .font_family(t.mono)
                                            .text_size(px(11.))
                                            .child(self.selectable(name.clone())),
                                    )
                                    .child(div().w(px(140.)).flex_none().child(self.labeled(
                                        Icon::Terminal,
                                        "Open in console",
                                        Action::Source(name),
                                        cx,
                                    ))),
                            )
                        }
                    }
                    if !isolates.is_empty() {
                        content = content
                            .child(self.heading("Isolates"))
                            .child(self.table_header(&[
                                ("Name", 0.),
                                ("Level", 96.),
                                ("State", 96.),
                                ("Modules", 200.),
                            ]));
                        for v in isolates {
                            content = content.child(
                                row()
                                    .min_h(px(28.))
                                    .px_3()
                                    .gap_3()
                                    .border_b_1()
                                    .border_color(t.border.opacity(0.6))
                                    .child(
                                        row()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .child(self.selectable(text(&v["name"]))),
                                            )
                                            .child(
                                                div()
                                                    .text_color(t.subtle)
                                                    .child(format!("#{}", text(&v["id"]))),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w(px(96.))
                                            .flex_none()
                                            .child(self.badge(text(&v["level"]), t.accent)),
                                    )
                                    .child(
                                        div()
                                            .w(px(96.))
                                            .flex_none()
                                            .text_color(if v["state"] == "running" {
                                                t.success
                                            } else {
                                                t.muted
                                            })
                                            .child(self.selectable(text(&v["state"]))),
                                    )
                                    .child(
                                        div()
                                            .w(px(200.))
                                            .flex_none()
                                            .truncate()
                                            .text_color(t.muted)
                                            .child({
                                                let m = array(&v["modules"])
                                                    .iter()
                                                    .map(text)
                                                    .collect::<Vec<_>>()
                                                    .join(", ");
                                                self.selectable(if m.is_empty() {
                                                    "—".into()
                                                } else {
                                                    m
                                                })
                                            }),
                                    ),
                            )
                        }
                    }
                }
                5 => {
                    let p = data("permissions");
                    content = content.child(self.table_header(&[
                        ("Permission", 220.),
                        ("State", 0.),
                        ("", 96.),
                    ]));
                    for s in array(&p["states"]) {
                        let state = text(&s["state"]);
                        content = content.child(
                        row()
                            .min_h(px(28.))
                            .px_3()
                            .gap_3()
                            .border_b_1()
                            .border_color(t.border.opacity(0.6))
                            .child(div().w(px(220.)).flex_none().child(self.selectable(text(&s["name"]))))
                            .child(div().flex_1().child(self.badge(
                                state.clone(),
                                match state.as_str() {
                                    "granted" => t.success,
                                    "denied" => t.error,
                                    _ => t.muted,
                                },
                            )))
                            .child(div().w(px(96.)).flex_none().when(s["prompts"] == true, |d| {
                                d.child(self.labeled(Icon::Reset, "Reset", Action::Send(json!({"cmd":"permissions","op":"reset","name":s["name"]})), cx))
                            })),
                    )
                    }
                    let decisions = array(&p["decisions"]);
                    if !decisions.is_empty() {
                        content = content
                            .child(self.heading("Decisions"))
                            .child(self.table_header(&[("Permission", 220.), ("Decision", 0.)]));
                        for d in decisions {
                            content =
                                content.child(self.pair(text(&d["name"]), text(&d["decision"])));
                        }
                    }
                    if let Some(file) = p["file"].as_str() {
                        content = content.child(self.pair("Stored in", file.to_owned()));
                    }
                }
                6 => {
                    let power = data("power");
                    content = content
                        .child(self.heading("System"))
                        .child(self.pair("Power scheme", text(&power["scheme"])))
                        .child(self.pair("Pressure", text(&power["pressure"])))
                        .child(self.pair("On battery", text(&power["onBattery"])))
                        .child(self.heading("Active holds"));
                    if array(&power["holds"]).is_empty() {
                        content = content.child(self.note(
                            "No active holds. Holds the app takes with skathi:power appear here.",
                        ))
                    } else {
                        content = content.child(self.table_header(&[
                            ("Reason", 0.),
                            ("Level", 120.),
                            ("Owner", 120.),
                            ("Held", 96.),
                        ]));
                    }
                    for h in array(&power["holds"]) {
                        content = content.child(
                            row()
                                .min_h(px(28.))
                                .px_3()
                                .gap_3()
                                .border_b_1()
                                .border_color(t.border.opacity(0.6))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(self.selectable(text(&h["reason"]))),
                                )
                                .child(
                                    div()
                                        .w(px(120.))
                                        .flex_none()
                                        .child(self.selectable(text(&h["level"]))),
                                )
                                .child(
                                    div()
                                        .w(px(120.))
                                        .flex_none()
                                        .text_color(t.muted)
                                        .child(self.selectable(text(&h["owner"]))),
                                )
                                .child(
                                    div()
                                        .w(px(96.))
                                        .flex_none()
                                        .font_family(t.mono)
                                        .text_size(px(11.))
                                        .child(
                                            self.selectable(format!("{} ms", text(&h["heldMs"]))),
                                        ),
                                ),
                        )
                    }
                }
                7 => content = content.children(self.media_rows(cx)),
                8 => {
                    if array(data("dialog")).is_empty() {
                        empty = Some((
                            Icon::Message,
                            "No pending dialogs",
                            "Scripted dialogs the app opens wait here until you answer them.",
                        ))
                    }
                    for d in array(data("dialog")) {
                        let id = &d["id"];
                        let mut actions = row().gap_2().pt_2().child(self.button(
                            "Cancel",
                            Action::Send(json!({"cmd":"dialog","op":"cancel","id":id})),
                            cx,
                        ));
                        if array(&d["buttons"]).is_empty() {
                            actions = actions.child(self.primary(
                                "Answer…",
                                Action::Prompt(
                                    "Absolute paths separated by |",
                                    json!({"cmd":"dialog","op":"answer","id":id}),
                                    String::new(),
                                ),
                                cx,
                            ))
                        }
                        for label in array(&d["buttons"]) {
                            actions = actions.child(self.button(
                                text(label),
                                Action::Send(
                                    json!({"cmd":"dialog","op":"choose","id":id,"button":label}),
                                ),
                                cx,
                            ))
                        }
                        let mut card = column()
                            .m_3()
                            .p_3()
                            .gap_1()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(t.border)
                            .child(
                                row()
                                    .gap_2()
                                    .child(icon(Icon::Message).size(px(14.)).text_color(t.accent))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(self.selectable(text(&d["what"]))),
                                    ),
                            );
                        for (k, v) in d.as_object().into_iter().flatten() {
                            if matches!(k.as_str(), "id" | "what" | "buttons") {
                                continue;
                            }
                            card = card.child(
                                row()
                                    .gap_3()
                                    .child(
                                        div()
                                            .w(px(120.))
                                            .flex_none()
                                            .text_color(t.muted)
                                            .child(self.selectable(k.clone())),
                                    )
                                    .child(div().flex_1().min_w_0().truncate().child(
                                        self.selectable(flat(v).unwrap_or_else(|| "—".into())),
                                    )),
                            )
                        }
                        content = content.child(card.child(actions));
                    }
                }
                9 => {
                    let list = data("effects");
                    let node = data("node");
                    if let Some(id) = self.style_node() {
                        bar = bar.child(self.labeled(
                            Icon::Inspect,
                            &format!("Inspect node #{id}"),
                            Action::Send(json!({"cmd":"effects","op":"node","node":id})),
                            cx,
                        ))
                    }
                    if !node.is_null() {
                        let id = &node["id"];
                        content = content
                            .child(
                                row()
                                    .px_2()
                                    .py_1()
                                    .gap_1()
                                    .child(self.labeled(
                                        Icon::ChevronLeft,
                                        &format!("Node {id}"),
                                        Action::Escape,
                                        cx,
                                    ))
                                    .child(div().flex_1())
                                    .child(self.labeled(
                                        Icon::Pencil,
                                        "Set shading",
                                        Action::Prompt(
                                            "CSS --shading value",
                                            json!({"cmd":"effects","op":"set","node":id}),
                                            node["value"].as_str().unwrap_or("none").into(),
                                        ),
                                        cx,
                                    ))
                                    .child(self.labeled(
                                        Icon::Reset,
                                        "Reset",
                                        Action::Send(
                                            json!({"cmd":"effects","op":"reset","node":id}),
                                        ),
                                        cx,
                                    )),
                            )
                            .child(self.heading("Properties"));
                        for (k, label) in [
                            ("tag", "Element"),
                            ("value", "Value"),
                            ("source", "Source"),
                            ("effect", "Effect"),
                            ("params", "Parameters"),
                            ("animated", "Animated"),
                            ("overridden", "Overridden"),
                            ("authored", "Authored"),
                            ("authoredSource", "Authored in"),
                            ("inline", "Inline"),
                        ] {
                            if let Some(v) = flat(&node[k]) {
                                content = content.child(self.pair(label, v));
                            }
                        }
                        let decls = array(&node["declarations"]);
                        if !decls.is_empty() {
                            content = content.child(self.heading("Declarations"));
                            for d in decls {
                                content = content.child(self.pair(
                                    format!(
                                        "{}{}",
                                        text(&d["selector"]),
                                        if d["state"] == "base" {
                                            String::new()
                                        } else {
                                            format!(":{}", text(&d["state"]))
                                        }
                                    ),
                                    format!(
                                        "{}{}",
                                        text(&d["value"]),
                                        if d["important"] == true {
                                            " !important"
                                        } else {
                                            ""
                                        }
                                    ),
                                ));
                            }
                        }
                    }
                    let nodes = array(&list["nodes"]);
                    if !nodes.is_empty() {
                        content = content
                            .child(self.heading("Shaded nodes"))
                            .child(self.table_header(&[("Node", 96.), ("Value", 0.)]));
                    }
                    for v in nodes {
                        let open =
                            Action::Send(json!({"cmd":"effects","op":"node","node":v["id"]}));
                        content = content.child(
                            self.table_row(
                                SharedString::from(format!("effect-{}", text(&v["id"]))),
                                vec![("Inspect".into(), open.clone())],
                                Some(open.clone()),
                                cx,
                            )
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |view, _, w, cx| view.act(open.clone(), w, cx)),
                            )
                            .child(
                                div()
                                    .w(px(96.))
                                    .flex_none()
                                    .font_family(t.mono)
                                    .text_size(px(11.))
                                    .child(format!("#{}", text(&v["id"]))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(t.mono)
                                    .text_size(px(11.))
                                    .child(self.selectable(text(&v["value"])).on_button()),
                            ),
                        )
                    }
                    let loaded = array(&list["loaded"]);
                    if !loaded.is_empty() {
                        content = content.child(self.heading("Loaded effects"));
                        for l in loaded {
                            content = content.child(self.pair(
                                text(&l["name"]),
                                format!(
                                    "#{} · {}",
                                    text(&l["id"]),
                                    if l["builtin"] == true {
                                        "built-in"
                                    } else {
                                        "app"
                                    }
                                ),
                            ));
                        }
                    }
                    let manifests = array(&list["manifests"]);
                    if !manifests.is_empty() {
                        content = content.child(self.heading("Manifests"));
                        for m in manifests {
                            content = content.child(self.pair(
                                text(&m["origin"]),
                                format!(
                                    "{}{}",
                                    if m["builtin"] == true {
                                        "built-in"
                                    } else {
                                        "app"
                                    },
                                    flat(&m["manifest"]["effects"])
                                        .map_or(String::new(), |e| format!(" · {e}"))
                                ),
                            ));
                        }
                    }
                    if nodes.is_empty()
                        && node.is_null()
                        && list["loaded"].as_array().is_none_or(Vec::is_empty)
                    {
                        empty = Some((Icon::Sparkles, "No shader effects", "Nodes with a --shading effect appear here. Select a node in Elements to inspect it."));
                    }
                }
                _ => {
                    if array(data("shaders")).is_empty() {
                        empty = Some((
                            Icon::Cube,
                            "No shader sets loaded",
                            "Run a window.gpu pass in the app, then refresh.",
                        ))
                    }
                    for s in array(data("shaders")) {
                        content = content.child(self.heading(text(&s["key"])));
                        let structs: Vec<(String, &Value)> = match &s["structs"] {
                            Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v)).collect(),
                            Value::Array(a) => a.iter().map(|v| (text(&v["name"]), v)).collect(),
                            _ => vec![],
                        };
                        for (name, st) in structs {
                            let fields = array(&st["members"])
                                .iter()
                                .map(|m| {
                                    let ty = &m["type"];
                                    format!(
                                        "{}: {}",
                                        text(&m["name"]),
                                        ty["wgsl"].as_str().map_or_else(|| text(ty), str::to_owned)
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join(", ");
                            content = content.child(self.pair(
                                format!("struct {name}"),
                                if fields.is_empty() {
                                    "—".into()
                                } else {
                                    fields
                                },
                            ));
                        }
                        for b in array(&s["bindings"]) {
                            content = content.child(self.pair(
                                format!(
                                    "@group({}) @binding({})",
                                    text(&b["group"]),
                                    text(&b["slot"])
                                ),
                                format!(
                                    "{} · {}",
                                    text(&b["type"]),
                                    if b["editable"] == true {
                                        "writable"
                                    } else {
                                        "GPUBuffer · read only"
                                    }
                                ),
                            ));
                            for field in array(&b["fields"]) {
                                content = content.child(self.shader_field(b, field, cx))
                            }
                        }
                    }
                }
            }
        }
        if section != 7 {
            bar = bar.child(self.tip(
                self.icon_button(Icon::Refresh, "Refresh", Action::Refresh, cx),
                "Refresh",
            ))
        }
        let tools = &self.tools;
        let (area, item) = match section {
            2 if !tools.store.is_empty() => (
                "app-records",
                json!([tools.database, tools.store]).to_string(),
            ),
            2 if !tools.database.is_empty() => ("app-stores", tools.database.clone()),
            9 => ("app-Effects", text(&data("node")["id"])),
            _ => ("", String::new()),
        };
        let area = if area.is_empty() {
            format!("app-{}", SECTIONS[section])
        } else {
            area.to_owned()
        };
        let body = match empty {
            Some((glyph, title, message)) => self.empty(glyph, title, message),
            None => fill().child(self.scroll_item(area, &item, content)),
        };
        row()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .child(nav)
            .child(fill().child(bar).child(body))
    }

    pub fn media_rows(&self, cx: &Context<Self>) -> Vec<Div> {
        let t = self.theme;
        [
            ("prefers-color-scheme", "light dark"),
            ("prefers-reduced-motion", "reduce no-preference"),
            ("orientation", "landscape portrait"),
            ("prefers-contrast", "more less custom no-preference"),
            ("forced-colors", "active none"),
            ("inverted-colors", "inverted none"),
            ("scripting", "enabled none"),
        ]
        .into_iter()
        .map(|(key, values)| {
            let selected = self.tools.media.get(key).map_or("system", String::as_str);
            row()
                .px_3()
                .min_h(px(36.))
                .gap_1()
                .border_b_1()
                .border_color(t.border.opacity(0.6))
                .child(
                    div()
                        .w(px(172.))
                        .flex_none()
                        .font_family(t.mono)
                        .text_size(px(11.))
                        .child(key),
                )
                .children(
                    std::iter::once("system")
                        .chain(values.split_whitespace())
                        .map(|v| {
                            self.chip(
                                v,
                                v == selected,
                                Action::Send(json!({"cmd":"emulate","feature":key,"value":v})),
                                cx,
                            )
                        }),
                )
        })
        .collect()
    }

    fn shader_field(&self, b: &Value, field: &Value, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let req = |op: &str| json!({"cmd":"shaders","op":op,"binding":b["binding"],"field":field["name"]});
        let mut line = row().px_3().py_1().gap_2().child(
            div()
                .w(px(152.))
                .child(self.selectable(text(&field["name"]))),
        );
        let v = &field["value"];
        let range = &field["range"];
        if field["color"] == true {
            let component = |i: usize| v[i].as_f64().unwrap_or(1.) as f32;
            line = line.child(div().size(px(21.)).rounded_sm().bg(Rgba {
                r: component(0),
                g: component(1),
                b: component(2),
                a: component(3),
            }));
        }
        let mut controls = column().gap_1();
        for (i, current) in array(v).iter().enumerate() {
            let (min, max) = if field["color"] == true {
                (0., 1.)
            } else if let (Some(min), Some(max)) = (range[0].as_f64(), range[1].as_f64())
                && max > min
            {
                (min, max)
            } else {
                break;
            };
            let value = current.as_f64().unwrap_or_default();
            let origin = std::rc::Rc::new(std::cell::Cell::new(0.));
            let x = origin.clone();
            let set = req("set");
            let values = array(v).to_vec();
            let color = if field["color"] == true {
                [0xd65454, 0x369562, 0x4186dd, 0x8e9198]
                    .get(i)
                    .map_or(t.accent, |n| rgb(*n).into())
            } else {
                t.accent
            };
            let label = if field["color"] == true {
                ["R", "G", "B", "A"].get(i).unwrap_or(&"").to_string()
            } else {
                min.to_string()
            };
            controls =
                controls.child(
                    row()
                        .gap_2()
                        .child(label)
                        .child(
                            div()
                                .id(SharedString::from(format!("range/{set}/{i}")))
                                .role(Role::Slider)
                                .w(px(160.))
                                .h(px(14.))
                                .bg(t.border)
                                .cursor_pointer()
                                .relative()
                                .child(
                                    gpui::canvas(
                                        move |bounds, _, _| x.set(f32::from(bounds.left())),
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .size_full(),
                                )
                                .child(div().bg(color).h_full().w(relative(
                                    ((value - min) / (max - min)).clamp(0., 1.) as f32,
                                )))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                        let slider = Slider {
                                            req: set.clone(),
                                            min,
                                            max,
                                            left: origin.get(),
                                            values: values.clone(),
                                            component: i,
                                        };
                                        v.send_tool(slider.update(f32::from(e.position.x)));
                                        v.tools.slider = Some(slider);
                                        cx.notify()
                                    }),
                                ),
                        )
                        .child(max.to_string()),
                )
        }
        line = line.child(controls);
        line.child(div().flex_1())
            .child(
                self.button(
                    text(v),
                    Action::Prompt(
                        if field["color"] == true {
                            "Color components [r,g,b,a]"
                        } else {
                            "Number or vector"
                        },
                        req("set"),
                        text(v),
                    ),
                    cx,
                )
                .text_color(t.accent),
            )
            .child(self.tip(
                self.icon_button(Icon::Reset, "Reset", Action::Send(req("reset")), cx),
                "Reset to the default",
            ))
    }
}
