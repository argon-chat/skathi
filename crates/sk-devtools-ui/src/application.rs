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
impl Inspector {
    pub fn application(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let section = self.tools.section;
        let mut nav = column()
            .id("app-nav")
            .overflow_y_scroll()
            .w(px(184.))
            .h_full()
            .bg(t.bar)
            .border_r_1()
            .border_color(t.border)
            .py_2();
        for (i, label) in SECTIONS.iter().enumerate() {
            if let Some(title) = match i {
                0 => Some("Storage"),
                3 => Some("Runtime"),
                7 => Some("Emulation & rendering"),
                _ => None,
            } {
                nav = nav.child(self.heading(title).text_size(px(12.)))
            }
            nav = nav.child(
                self.button(*label, Action::Section(i), cx)
                    .h(px(29.))
                    .pl_4()
                    .justify_start()
                    .when(i == section, |b| b.bg(t.selection).text_color(t.accent)),
            )
        }
        let mut content = div()
            .id(("section", section))
            .flex_1()
            .min_h_0()
            .overflow_scroll();
        let data = |k: &str| self.tools.get(k);
        let mut bar = self
            .toolbar()
            .child(
                div()
                    .pl_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(SECTIONS[section]),
            )
            .child(div().flex_1());
        if section != 7 {
            bar = bar.child(self.button("Refresh", Action::Refresh, cx))
        }
        let mut empty = None;
        match section {
            0 | 1 => {
                let area = if section == 0 { "local" } else { "session" };
                let entries = array(&data(area)["entries"]);
                bar = bar.child(
                    self.button(
                        "+ Add entry",
                        Action::Prompt(
                            "New storage key",
                            json!({"cmd":"new-key","area":area}),
                            String::new(),
                        ),
                        cx,
                    )
                    .text_color(t.accent),
                );
                if entries.is_empty() {
                    empty = Some("Storage is empty. Add an entry or save a value in the app.")
                }
                for (i, e) in entries.iter().enumerate() {
                    let key = text(&e["key"]);
                    let value = text(&e["value"]);
                    content = content.child(
                        row()
                            .id(("entry", i))
                            .px_3()
                            .py_1()
                            .border_b_1()
                            .border_color(t.border)
                            .child(
                                div()
                                    .w(px(215.))
                                    .text_color(t.tag)
                                    .truncate()
                                    .child(key.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(t.mono)
                                    .truncate()
                                    .child(value.clone()),
                            )
                            .child(
                                self.button(
                                    "Edit",
                                    Action::Prompt(
                                        "Edit value",
                                        storage(area, &key, Some("")),
                                        value,
                                    ),
                                    cx,
                                )
                                .text_color(t.accent),
                            )
                            .child(
                                self.button("Delete", Action::Send(storage(area, &key, None)), cx)
                                    .text_color(t.error),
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
                        content = content
                            .child(self.note(format!("No databases. {}", text(&list["backend"]))))
                    }
                    for entry in array(&list["databases"]) {
                        content=content.child(row().child(self.button(format!("› {}   ·   v{}",text(&entry["name"]),text(&entry["version"])),Action::Send(json!({"cmd":"indexeddb","op":"schema","database":entry["name"]})),cx).text_color(t.accent)))
                    }
                } else if store.is_empty() {
                    content = content.child(self.button(format!("‹  {db}"), Action::Escape, cx));
                    for s in array(&data("schema")["stores"]) {
                        content=content.child(row().child(self.button(format!("› {}   ·   {} records",text(&s["name"]),text(&s["count"])),Action::Send(json!({"cmd":"indexeddb","op":"records","database":db,"store":s["name"]})),cx).text_color(t.accent)))
                        .child(self.pair("Key path",text(&s["keyPath"]))).child(self.pair("Auto increment",text(&s["autoIncrement"]))).child(self.object(format!("indexes/{}",s["name"]),"Indexes",&s["indexes"],cx).px_3())
                    }
                } else {
                    content = content.child(row().child(self.button(
                        format!("‹  {db}  /  {store}"),
                        Action::Escape,
                        cx,
                    )));
                    let page = data("records");
                    for (i, r) in array(&page["records"]).iter().enumerate() {
                        let key = &r["primaryKey"];
                        let value = plain(&r["value"]);
                        let mut actions = row()
                            .id(("record", i))
                            .px_2()
                            .bg(t.bar)
                            .child(text(&key["preview"]))
                            .child(div().flex_1());
                        if let Some(k) = plain(key) {
                            let req = |op: &str| json!({"cmd":"idb-edit","op":op,"database":db,"store":store,"key":k.to_string()});
                            if let Some(v) = &value {
                                actions = actions.child(self.button(
                                    "Edit JSON",
                                    Action::Prompt("Replace JSON value", req("set"), v.to_string()),
                                    cx,
                                ))
                            }
                            actions = actions.child(
                                self.button("Delete", Action::Send(req("remove")), cx)
                                    .text_color(t.error),
                            )
                        }
                        content = content.child(actions).child(
                            self.object(
                                format!("record/{db}/{store}/{i}"),
                                "",
                                value.as_ref().unwrap_or(&r["value"]),
                                cx,
                            )
                            .px_3(),
                        )
                    }
                    if page["hasMore"] == true {
                        content=content.child(self.button("Next page",Action::Send(json!({"cmd":"indexeddb","op":"records","database":db,"store":store,"after":page["nextCursor"]})),cx))
                    }
                }
            }
            3 => {
                for win in self.model.windows.iter().flat_map(|w| &w.windows) {
                    content = content.child(
                        row()
                            .px_3()
                            .py_1()
                            .child(format!(
                                "{}   ·   {}   ·   {} × {}",
                                win.title, win.kind, win.viewport.w, win.viewport.h
                            ))
                            .child(div().flex_1())
                            .child(self.button(
                                "Screenshot",
                                Action::Send(json!({"cmd":"screenshot","window":win.id})),
                                cx,
                            )),
                    )
                }
                if let Some(path) = data("screenshot")["path"].as_str() {
                    content = content.child(self.pair("Saved to", path.to_owned())).child(
                        gpui::img(PathBuf::from(path))
                            .w_full()
                            .h(px(360.))
                            .object_fit(gpui::ObjectFit::Contain),
                    )
                }
            }
            4 => {
                for s in array(data("sources")) {
                    let name = text(s);
                    content = content.child(
                        row()
                            .px_3()
                            .py_1()
                            .child(name.clone())
                            .child(div().flex_1())
                            .child(
                                self.button("Inspect source", Action::Source(name), cx)
                                    .text_color(t.accent),
                            ),
                    )
                }
                for v in array(data("isolates")) {
                    content = content.child(
                        self.object(format!("isolate/{}", v["id"]), &text(&v["name"]), v, cx)
                            .px_3(),
                    )
                }
            }
            5 => {
                for p in array(&data("permissions")["states"]) {
                    content = content.child(
                        row()
                            .px_3()
                            .py_1()
                            .border_b_1()
                            .border_color(t.border)
                            .child(div().w(px(220.)).child(text(&p["name"])))
                            .child(div().flex_1().text_color(t.value).child(text(&p["state"])))
                            .when(p["prompts"] == true, |r| {
                                r.child(self.button(
                                    "Reset",
                                    Action::Send(
                                        json!({"cmd":"permissions","op":"reset","name":p["name"]}),
                                    ),
                                    cx,
                                ))
                            }),
                    )
                }
                content = content.child(
                    self.object(
                        "permissions".into(),
                        "Decisions",
                        &data("permissions")["decisions"],
                        cx,
                    )
                    .px_3(),
                )
            }
            6 => {
                let power = data("power");
                content = content
                    .child(self.pair("Power scheme", text(&power["scheme"])))
                    .child(self.pair("Pressure", text(&power["pressure"])))
                    .child(self.pair("On battery", text(&power["onBattery"])));
                if array(&power["holds"]).is_empty() {
                    empty = Some("No active holds.")
                }
                for h in array(&power["holds"]) {
                    content = content.child(self.pair(
                        text(&h["reason"]),
                        format!(
                            "{} · {} · {} ms · {}",
                            text(&h["level"]),
                            text(&h["owner"]),
                            text(&h["heldMs"]),
                            text(&h["backend"])
                        ),
                    ))
                }
            }
            7 => {
                for (key, values) in [
                    ("orientation", "landscape portrait"),
                    ("prefers-contrast", "more less custom no-preference"),
                    ("forced-colors", "active none"),
                    ("inverted-colors", "inverted none"),
                    ("scripting", "enabled none"),
                ] {
                    let selected = self.tools.media.get(key).map_or("system", String::as_str);
                    content = content.child(
                        row()
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(t.border)
                            .child(div().w(px(172.)).child(key))
                            .children(
                                std::iter::once("system")
                                    .chain(values.split_whitespace())
                                    .map(|v| {
                                        self.toggle(
                                            v,
                                            v == selected,
                                            Action::Send(
                                                json!({"cmd":"media","feature":key,"value":v}),
                                            ),
                                            cx,
                                        )
                                    }),
                            ),
                    )
                }
            }
            8 => {
                if array(data("dialog")).is_empty() {
                    empty = Some("No pending scripted dialogs.")
                }
                for d in array(data("dialog")) {
                    let id = &d["id"];
                    let mut line =
                        row()
                            .id(("dialog", id.as_u64().unwrap_or_default()))
                            .child(self.button(
                                "Cancel",
                                Action::Send(json!({"cmd":"dialog","op":"cancel","id":id})),
                                cx,
                            ));
                    if array(&d["buttons"]).is_empty() {
                        line = line.child(self.button(
                            "Answer",
                            Action::Prompt(
                                "Absolute paths separated by |",
                                json!({"cmd":"dialog","op":"answer","id":id}),
                                String::new(),
                            ),
                            cx,
                        ))
                    }
                    for label in array(&d["buttons"]) {
                        line = line.child(self.button(
                            text(label),
                            Action::Send(
                                json!({"cmd":"dialog","op":"choose","id":id,"button":label}),
                            ),
                            cx,
                        ))
                    }
                    content = content
                        .child(self.object(format!("dialog/{id}"), &text(&d["what"]), d, cx))
                        .child(line);
                }
            }
            9 => {
                let list = data("effects");
                let node = data("node");
                if let Some(id) = self.selected {
                    bar = bar.child(self.button(
                        format!("Inspect node #{id}"),
                        Action::Send(json!({"cmd":"effects","op":"node","node":id})),
                        cx,
                    ))
                }
                if !node.is_null() {
                    let id = &node["id"];
                    content = content
                        .child(
                            row()
                                .child(self.button(format!("‹ Node {id}"), Action::Escape, cx))
                                .child(self.button(
                                    "Set shading",
                                    Action::Prompt(
                                        "CSS --shading value",
                                        json!({"cmd":"effects","op":"set","node":id}),
                                        node["value"].as_str().unwrap_or("none").into(),
                                    ),
                                    cx,
                                ))
                                .child(self.button(
                                    "Reset",
                                    Action::Send(json!({"cmd":"effects","op":"reset","node":id})),
                                    cx,
                                )),
                        )
                        .child(
                            self.object(format!("effect/{id}"), "Properties", node, cx)
                                .px_3(),
                        )
                }
                for v in array(&list["nodes"]) {
                    content = content.child(row().child(self.button(
                        format!("› #{}   {}", text(&v["id"]), text(&v["value"])),
                        Action::Send(json!({"cmd":"effects","op":"node","node":v["id"]})),
                        cx,
                    )))
                }
                for key in ["loaded", "manifests"] {
                    content = content.child(self.object(key.into(), key, &list[key], cx).px_3())
                }
            }
            _ => {
                if array(data("shaders")).is_empty() {
                    empty = Some("No shader sets loaded. Run a window.gpu pass, then refresh.")
                }
                for s in array(data("shaders")) {
                    content = content.child(self.heading(text(&s["key"]))).child(
                        self.object(format!("shader/{}", s["id"]), "Structs", &s["structs"], cx)
                            .px_3(),
                    );
                    for b in array(&s["bindings"]) {
                        content = content.child(self.pair(
                            format!("{}.{}", text(&b["group"]), text(&b["slot"])),
                            format!(
                                "{}  ·  {}",
                                text(&b["type"]),
                                if b["editable"] == true {
                                    "Writer"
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
        if let Some(message) = empty {
            content = content.child(self.note(message))
        }
        row()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .child(nav)
            .child(fill().child(bar).child(content))
    }

    fn shader_field(&self, b: &Value, field: &Value, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let req = |op: &str| json!({"cmd":"shaders","op":op,"binding":b["binding"],"field":field["name"]});
        let mut line = row()
            .px_3()
            .py_1()
            .gap_2()
            .child(div().w(px(152.)).child(text(&field["name"])));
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
            .child(self.button("Reset", Action::Send(req("reset")), cx))
    }
}
