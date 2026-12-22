use super::*;
use gpui::{Point, TestAppContext, TestDispatcher, VisualTestContext};

#[test]
fn keyboard_search_drawer_selection_and_copy() {
    let mut cx = TestAppContext::build_with_text_system(
        TestDispatcher::new(42),
        None,
        gpui_platform_windows::test_text_system().unwrap(),
    );
    cx.update(sk_elements::init);
    let handle = cx.add_window(|w, cx| {
        let (client, _) = Client::connect(std::env::temp_dir().join("sk-missing-test-slot"));
        let mut v = Inspector::new(client, None, PathBuf::new(), Hooks::default(), w, cx);
        let span = json!({"id":3,"tag":"span","kind":"element"});
        let main = json!({"id":2,"kind":"element","tag":"main","children":[span]});
        let root = json!({"id":1,"kind":"root","tag":"root","children":[main]});
        v.event(
            Event::Push(json!({"event":"tree","seq":10,"root":root})),
            cx,
        );
        v.log("log", "first".into());
        v.log("warn", "second".into());
        v
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), "tab enter");
    handle
        .read_with(&cx, |v, _| assert_eq!(v.menu, Some(Menu::Windows)))
        .unwrap();
    cx.simulate_keystrokes(handle.into(), "escape down");
    handle
        .read_with(&cx, |v, _| assert_eq!(v.path(), vec![1, 2, 3]))
        .unwrap();
    cx.simulate_keystrokes(handle.into(), "ctrl-f");
    cx.simulate_input(handle.into(), "main");
    handle
        .read_with(&cx, |v, _| assert_eq!(v.selected, Some(2)))
        .unwrap();
    cx.simulate_keystrokes(handle.into(), "ctrl-shift-p escape");
    handle
        .read_with(&cx, |v, _| {
            assert!(v.search);
            assert!(v.menu.is_none())
        })
        .unwrap();
    cx.simulate_keystrokes(handle.into(), "escape ctrl-2");
    cx.simulate_input(handle.into(), "1+2");
    handle
        .update(&mut cx, |v, w, cx| {
            assert_eq!(v.panel, 1);
            assert_eq!(v.shared.core.borrow().doc().text(), "1+2");
            v.focus.focus(w, cx);
            v.selection.select(1, false);
            v.selection.select(0, true);
            cx.notify();
        })
        .unwrap();
    cx.simulate_keystrokes(handle.into(), "ctrl-c");
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().unwrap(),
        "first\nsecond"
    );
    cx.simulate_keystrokes(handle.into(), "ctrl-l ctrl-1 ctrl-`");
    handle
        .read_with(&cx, |v, _| {
            assert!(v.drawer);
            assert!(v.lines().is_empty())
        })
        .unwrap();
}
#[test]
fn control_actions_use_focused_fields_and_current_selection() {
    let mut cx = TestAppContext::build_with_text_system(
        TestDispatcher::new(73),
        None,
        gpui_platform_windows::test_text_system().unwrap(),
    );
    cx.update(sk_elements::init);
    let handle = cx.open_window(size(px(480.), px(360.)), |w, cx| {
        let (client, _) = Client::connect(std::env::temp_dir().join("sk-missing-test-slot"));
        let mut v = Inspector::new(client, None, PathBuf::new(), Hooks::default(), w, cx);
        v.version = 2;
        let main = json!({"id":2,"kind":"element","tag":"main","classes":["mark"]});
        let root = json!({"id":1,"kind":"root","tag":"root","children":[main]});
        v.event(Event::Push(json!({"event":"tree","seq":5,"root":root})), cx);
        v
    });
    let mut send = |req: Value| {
        let data = handle
            .update(&mut cx, |v, w, cx| v.control(req, w, cx).unwrap())
            .unwrap();
        cx.run_until_parked();
        data
    };
    send(json!({"cmd":"ui-action","action":"key","key":"ctrl+f"}));
    assert_eq!(
        send(json!({"cmd":"ui-action","action":"type","text":".mark"}))["matches"],
        json!([2])
    );
    send(json!({"cmd":"ui-action","action":"key","key":"escape"}));
    send(json!({"cmd":"ui-action","action":"palette","name":"Add declaration"}));
    assert_eq!(
        send(json!({"cmd":"ui-action","action":"type","text":"margin-left: 41px"}))["field"],
        "margin-left: 41px"
    );
    send(json!({"cmd":"ui-action","action":"key","key":"enter"}));
    send(json!({"cmd":"ui-action","action":"panel","panel":"Console"}));
    assert_eq!(
        send(json!({"cmd":"ui-action","action":"type","text":"$0.__skId"}))["input"],
        "$0.__skId"
    );
    send(json!({"cmd":"ui-action","action":"key","key":"enter"}));
    assert_eq!(
        send(json!({"cmd":"ui-action","action":"key","key":"up"}))["input"],
        "$0.__skId"
    );
    send(json!({"cmd":"ui-action","action":"palette","name":"Dark theme"}));
    assert_eq!(send(json!({"cmd":"ui-state"}))["theme"], "dark");
    handle
        .update(&mut cx, |v, w, cx| {
            v.completing = true;
            v.event(
                Event::Reply {
                    request: json!({"cmd":"complete","node":2,"text":"$0.__skId","cursor":9}),
                    result: Ok(json!({"from":3,"items":["__skId"]})),
                },
                cx,
            );
            assert_eq!(v.state(w, cx)["items"], json!(["__skId"]));
            let win = |id: u64, owner: Option<u64>| {
                json!({
                    "id":id, "kind":"test", "title":format!("Window {id}"), "root":1, "owner":owner,
                    "focused":false,"hovered":false,"scale":1,
                    "viewport":{"w":10,"h":10},"screen":{"x":0,"y":0,"w":10,"h":10},
                })
            };
            v.event(
                Event::Push(json!({
                    "event":"windows","pid":88,"inspectors":[],
                    "windows":[win(1,None), win(2,Some(1)), win(3,Some(1)), win(4,Some(2))]
                })),
                cx,
            );
            v.act(Action::Panel(2), w, cx);
            v.act(Action::Search, w, cx);
            v.tools.net.search = "/probe".into();
            v.key("escape", w, cx);
            assert!(v.tools.net.search.is_empty());
            v.tools.data.insert("trace".into(), json!({"sessionId":2}));
            let page = json!({"cmd":"trace","op":"frames"});
            v.tool_reply(
                &page,
                &Ok(json!({"sessionId":2,"offset":0,"frames":[{"id":7,"marks":["Probe"]}]})),
            );
            v.tool_reply(
                &page,
                &Ok(json!({"sessionId":2,"offset":1,"frames":[{"id":8}]})),
            );
            assert_eq!(
                v.tools.get("frames")["frames"][0]["marks"],
                json!(["Probe"])
            );
            assert_eq!(v.tools.get("frames")["frames"][1]["id"], 8);
            v.tools.frame = Some(7);
            let request = json!({"cmd":"trace","op":"frame","frameId":7});
            v.tool_reply(
                &request,
                &Ok(json!({"sessionId":2,"offset":0.0,"nextOffset":1,"spans":[1]})),
            );
            v.tool_reply(
                &request,
                &Ok(json!({"sessionId":2,"offset":1.0,"spans":[2]})),
            );
            assert_eq!(v.tools.get("frame")["spans"], json!([1, 2]));
            v.act(Action::Menu(Menu::Windows), w, cx);
            assert!(v.choices(cx)[2].ends_with("Window 4"));
            v.act(Action::Choose(2), w, cx);
            assert_eq!(v.window, Some(4));
            v.event(
                Event::Offline {
                    disabled: true,
                    reason: "Disconnected".into(),
                },
                cx,
            );
            assert_eq!(v.state(w, cx)["disabled"], true);
        })
        .unwrap();
}

struct Shell<'a> {
    cx: &'a mut VisualTestContext,
    view: Entity<Inspector>,
}
impl Shell<'_> {
    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Inspector, &mut Window, &mut Context<Inspector>) -> R,
    ) -> R {
        let view = self.view.clone();
        let out = self.cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                let out = f(v, w, cx);
                cx.notify();
                out
            })
        });
        self.cx.run_until_parked();
        out
    }
    fn act(&mut self, action: Action) {
        self.update(|v, w, cx| v.act(action, w, cx))
    }
    fn push(&mut self, event: Value) {
        self.update(|v, _, cx| v.event(Event::Push(event), cx))
    }
    fn scroll(&mut self, area: &str, y: f32) {
        let handle = self.update(|v, _, _| v.scrolls.find(area).unwrap());
        handle.set_offset(point(px(0.), px(-y)));
        self.update(|_, _, _| {})
    }
    fn at(&mut self, area: &str) -> f32 {
        self.update(|v, _, _| -f32::from(v.scrolls.find(area).unwrap().offset().y))
    }
    fn end(&mut self, area: &str) -> f32 {
        self.update(|v, _, _| f32::from(v.scrolls.find(area).unwrap().max_offset().y))
    }
    fn bounds(&mut self, text: &str) -> Bounds<Pixels> {
        self.update(|v, _, _| v.texts.borrow().bounds_of(text))
            .unwrap_or_else(|| panic!("{text:?} is not on screen"))
    }
    fn press(&mut self, at: Point<Pixels>, button: MouseButton) {
        self.cx.simulate_mouse_down(at, button, Default::default())
    }
    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.press(from, MouseButton::Left);
        self.cx
            .simulate_mouse_move(to, MouseButton::Left, Default::default());
        self.cx
            .simulate_mouse_up(to, MouseButton::Left, Default::default())
    }
    fn copied(&mut self) -> String {
        self.cx.simulate_keystrokes("ctrl-c");
        self.clipboard()
    }
    fn clipboard(&mut self) -> String {
        let item = self.cx.read_from_clipboard();
        item.and_then(|c| c.text()).unwrap_or_default()
    }
}

fn shell(run: impl FnOnce(&mut Shell)) {
    let mut cx = TestAppContext::build_with_text_system(
        TestDispatcher::new(11),
        None,
        gpui_platform_windows::test_text_system().unwrap(),
    );
    cx.update(sk_elements::init);
    let handle = cx.open_window(size(px(1100.), px(700.)), |w, cx| {
        let (client, _) = Client::connect(std::env::temp_dir().join("sk-missing-test-slot"));
        let mut v = Inspector::new(client, None, PathBuf::new(), Hooks::default(), w, cx);
        v.version = 2;
        v
    });
    let view = handle.entity(&cx).unwrap();
    let mut cx = VisualTestContext::from_window(handle.into(), &cx);
    cx.run_until_parked();
    run(&mut Shell { cx: &mut cx, view })
}

fn logs(range: std::ops::Range<u64>) -> Value {
    let entries: Vec<_> = range
        .map(|n| json!({"seq":n,"kind":"log","at":n,"text":format!("line {n}")}))
        .collect();
    json!({"event":"logs","entries":entries})
}

#[test]
fn every_area_keeps_its_place_across_tabs() {
    shell(|ui| {
        let rows: Vec<_> = (0..200)
            .map(|n| json!({"seq":n,"kind":"fetch","url":format!("http://host/item-{n}"),"at":n,"ms":2}))
            .collect();
        ui.push(json!({"event":"net","entries":rows}));
        ui.act(Action::Panel(2));
        ui.scroll("net-table", 900.);
        let detail = |ui: &mut Shell, seq: u64| {
            let headers: Vec<_> = (0..80).map(|n| json!([format!("x-{n}"), "v"])).collect();
            ui.act(Action::Send(json!({"cmd":"net_detail","seq":seq})));
            ui.update(|v, _, cx| {
                let result = Ok(json!({
                    "entry":{"url":"http://host/","kind":"fetch"},"request":{"headers":headers},
                    "response":{"headers":headers},
                }));
                let request = json!({"cmd":"net_detail","seq":seq});
                v.event(Event::Reply { request, result }, cx)
            });
        };
        detail(ui, 40);
        ui.scroll("net-detail-Headers", 300.);
        ui.act(Action::NetTab(1));
        ui.act(Action::Panel(4));
        ui.act(Action::Panel(2));
        ui.act(Action::NetTab(0));
        assert_eq!(ui.at("net-table"), 900.);
        assert_eq!(ui.at("net-detail-Headers"), 300.);
        detail(ui, 40);
        assert_eq!(ui.at("net-detail-Headers"), 300.);
        detail(ui, 41);
        assert_eq!(ui.at("net-detail-Headers"), 0.);
    });
}

#[test]
fn the_console_follows_new_lines_only_from_its_end() {
    shell(|ui| {
        ui.act(Action::Panel(1));
        ui.push(logs(0..200));
        assert!(ui.end("logs") > 1000.);
        assert_eq!(ui.at("logs"), ui.end("logs"));
        ui.act(Action::Panel(2));
        ui.push(logs(200..260));
        ui.act(Action::Panel(1));
        assert_eq!(ui.at("logs"), ui.end("logs"));
        ui.scroll("logs", 500.);
        ui.push(logs(260..300));
        ui.act(Action::Panel(2));
        ui.act(Action::Panel(1));
        assert_eq!(ui.at("logs"), 500.);
        ui.update(|v, _, _| v.log("input", "1".into()));
        assert_eq!(ui.at("logs"), ui.end("logs"));
    });
}

#[test]
fn dragging_selects_text_and_a_click_stays_a_click() {
    shell(|ui| {
        ui.act(Action::Panel(1));
        ui.push(logs(0..3));
        let (from, to) = (ui.bounds("line 0"), ui.bounds("line 2"));
        let inside = |b: Bounds<Pixels>, x: f32| point(b.left() + px(x), b.center().y);
        ui.drag(inside(from, 0.), inside(to, 400.));
        assert_eq!(ui.copied(), "line 0\nline 1\nline 2");

        let long = "word ".repeat(400);
        let issue = json!({
            "id":"a","kind":"css","severity":"warning","title":long,"message":"Not supported.",
            "help":"Use another property.",
        });
        ui.act(Action::Panel(issues::ISSUES));
        ui.update(|v, _, _| v.issues_reply(json!({"revision":1,"issues":[issue]})));
        let title = ui.bounds(&long);
        ui.drag(inside(title, 1.), point(title.right(), title.center().y));
        assert_eq!(ui.copied(), long);
        assert!(ui.update(|v, _, _| v.issues.open.is_empty()));
        ui.drag(inside(title, 40.), inside(title, 41.));
        assert!(ui.update(|v, _, _| v.issues.open.contains("a")));
        assert_eq!(ui.update(|v, _, _| v.selected_text()), "");

        let (message, help) = (
            ui.bounds("Not supported."),
            ui.bounds("Use another property."),
        );
        ui.drag(inside(message, 0.), inside(help, 600.));
        ui.press(inside(message, 5.), MouseButton::Right);
        ui.update(|v, w, cx| {
            assert_eq!(v.menu, Some(Menu::Actions));
            cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
            v.act(Action::Choose(0), w, cx)
        });
        assert_eq!(ui.clipboard(), "Not supported.\nUse another property.");
    });
}

#[test]
fn select_all_and_copy_follow_the_last_click() {
    shell(|ui| {
        ui.act(Action::Panel(1));
        ui.push(logs(0..3));
        let line = ui.bounds("line 0");
        ui.drag(line.origin, point(line.right(), line.center().y));
        assert_eq!(ui.copied(), "line 0");
        ui.update(|v, w, cx| {
            v.editor.focus_handle(cx).focus(w, cx);
            v.key("shift+tab", w, cx)
        });
        ui.cx.simulate_keystrokes("space");
        assert_eq!(ui.copied(), "line 2");
        assert_eq!(ui.update(|v, _, _| v.selected_text()), "");

        ui.push(json!({"event":"net","entries":[
            {"seq":1,"kind":"fetch","url":"http://host/item","at":1,"ms":2}]}));
        ui.act(Action::Panel(2));
        ui.act(Action::Send(json!({"cmd":"net_detail","seq":1})));
        ui.update(|v, _, cx| {
            let headers = json!([["accept", "x-first"]]);
            let result = Ok(json!({
                "entry":{"url":"http://host/item","kind":"fetch"},
                "request":{"headers":headers},"response":{"headers":[]},
            }));
            let request = json!({"cmd":"net_detail","seq":1});
            v.event(Event::Reply { request, result }, cx)
        });
        let cell = ui.bounds("item");
        ui.drag(cell.origin, point(cell.right(), cell.center().y));
        assert_eq!(ui.copied(), "item");
        let value = ui.bounds("x-first");
        ui.press(value.center(), MouseButton::Right);
        assert_eq!(ui.update(|v, _, _| v.selected_text()), "item");
        ui.act(Action::Escape);

        let area = ui.update(|v, _, _| v.scrolls.find("net-detail-Headers").unwrap().bounds());
        let blank = point(area.right() - px(40.), area.bottom() - px(6.));
        ui.press(blank, MouseButton::Left);
        ui.cx.simulate_keystrokes("ctrl-a");
        assert!(ui.copied().contains("x-first"));

        ui.update(|v, w, cx| {
            v.comp_field.update(cx, |f, cx| f.focus(w, cx));
            assert!(!v.key("ctrl+a", w, cx));
        });
    });
}

#[test]
fn a_page_of_records_that_does_not_load_leaves_the_cursor() {
    shell(|ui| {
        let page = |after: Value| json!({"cmd":"indexeddb","op":"records","database":"a/b","store":"c","after":after});
        let reply = |ui: &mut Shell, request: Value, result| {
            ui.update(|v, _, cx| v.event(Event::Reply { request, result }, cx))
        };
        let after = |ui: &mut Shell| ui.update(|v, _, _| v.tools.after.clone());
        ui.act(Action::Send(
            json!({"cmd":"indexeddb","op":"schema","database":"a/b"}),
        ));
        ui.act(Action::Send(page(Value::Null)));
        reply(ui, page(Value::Null), Ok(json!({"records":[]})));
        ui.act(Action::Send(page("01".into())));
        reply(ui, page("01".into()), Ok(json!({"records":[]})));
        assert_eq!(after(ui), "01");
        ui.act(Action::Send(page("02".into())));
        let failure = sk_devtools_client::Failure {
            message: "gone".into(),
            unavailable: false,
        };
        reply(ui, page("02".into()), Err(failure));
        assert_eq!(after(ui), "01");
    });
}

#[test]
fn a_heap_snapshot_is_only_awaited_from_the_connection_that_was_asked() {
    shell(|ui| {
        let busy = |ui: &mut Shell| ui.update(|v, _, _| v.heap_state()["busy"] == true);
        let event = |ui: &mut Shell, event| ui.update(|v, _, cx| v.event(event, cx));
        let offline = || Event::Offline {
            disabled: false,
            reason: "Disconnected".into(),
        };
        let take = || Action::Heap(heap::HeapOp::Take);
        event(ui, Event::Connected(2, Vec::new()));
        ui.act(take());
        assert!(busy(ui));
        event(ui, offline());
        assert!(!busy(ui));
        ui.act(take());
        assert!(!busy(ui));

        event(ui, Event::Connected(2, Vec::new()));
        ui.act(take());
        assert!(busy(ui));
        event(ui, Event::Connected(2, Vec::new()));
        assert!(!busy(ui));
    });
}

#[test]
fn important_layer_reversal_and_inline_styles() {
    let rule = |order, layer| {
        json!({"order":order,"selector":"div","specificity":1,"state":"base","layer":layer,
        "declarations":[{"property":"color","value":"red","important":true},{"property":"margin-left","value":"4px"}]})
    };
    let rules: Rules = serde_json::from_value(
        json!({"id":1,"count":3,"rules":[rule(1,"a"),rule(2,"a"),rule(3,"b")]}),
    )
    .unwrap();
    let mut styles: Styles = serde_json::from_value(
        json!({"id":1,"hovered":false,"paintedTextLines":[],"computed":{},
        "inline":[{"property":"margin","value":"2px"},{"property":"color","value":"blue"}]}),
    )
    .unwrap();
    assert_eq!(
        model::winners(&rules, Some(&styles), &[]),
        HashSet::from([(2, 0), (u32::MAX, 0)])
    );
    styles.inline[1].important = true;
    assert_eq!(
        model::winners(&rules, Some(&styles), &[]),
        HashSet::from([(u32::MAX, 1), (u32::MAX, 0)])
    );
}
#[test]
fn an_app_without_heap_snapshots_keeps_the_rest_of_the_panel() {
    let mut cx = TestAppContext::build_with_text_system(
        TestDispatcher::new(17),
        None,
        gpui_platform_windows::test_text_system().unwrap(),
    );
    cx.update(sk_elements::init);
    let handle = cx.add_window(|w, cx| {
        let (client, _) = Client::connect(std::env::temp_dir().join("sk-missing-test-slot"));
        let mut v = Inspector::new(client, None, PathBuf::new(), Hooks::default(), w, cx);
        v.version = 2;
        v.act(Action::Panel(4), w, cx);
        v.event(
            Event::Reply {
                request: json!({"cmd":"heap","op":"list"}),
                result: Err(sk_devtools_client::Failure {
                    message: "unknown command `heap`".into(),
                    unavailable: false,
                }),
            },
            cx,
        );
        v
    });
    cx.run_until_parked();
    handle
        .update(&mut cx, |v, w, cx| {
            assert!(v.errors[4].is_none());
            v.act(Action::Heap(heap::HeapOp::Show(true)), w, cx);
            v.act(Action::Heap(heap::HeapOp::Take), w, cx);
            let state = v.heap_state();
            assert!(state["unavailable"].is_string());
            assert_eq!(state["busy"], false);
        })
        .unwrap();
    cx.run_until_parked();
}

#[test]
fn what_destroys_data_is_confirmed_first() {
    let mut cx = TestAppContext::build_with_text_system(
        TestDispatcher::new(19),
        None,
        gpui_platform_windows::test_text_system().unwrap(),
    );
    cx.update(sk_elements::init);
    let handle = cx.add_window(|w, cx| {
        let (client, _) = Client::connect(std::env::temp_dir().join("sk-missing-test-slot"));
        Inspector::new(client, None, PathBuf::new(), Hooks::default(), w, cx)
    });
    handle
        .update(&mut cx, |v, w, cx| {
            let part = |name: &str, kind: &str, preview: &str| {
                json!({"name":name,"value":{"type":kind,"preview":preview,"truncated":false,"children":[]}})
            };
            let key = json!({"type":"Array","preview":"Array(4)","truncated":false,"children":[
                part("0", "String", "a"), part("1", "Date", "Date(5)"), part("2", "Binary", "00ff"),
                part("3", "Number", "985.6906946328695")]});
            let menu = v.record_menu("db", "store", &json!({"primaryKey":key,"value":{"type":"Map","preview":"Map(1)"}}));
            let [(_, delete)] = &menu[..] else {
                panic!("{menu:?}")
            };
            v.act(delete.clone(), w, cx);
            let confirm = v.state(w, cx)["confirm"].take();
            assert_eq!(confirm["request"]["op"], "remove");
            assert_eq!(
                serde_json::from_str::<Value>(confirm["request"]["key"].as_str().unwrap()).unwrap(),
                json!(["a", {"date":5.0}, {"binary":"00ff"}, 985.6906946328695])
            );
            v.act(Action::Escape, w, cx);
            assert!(v.state(w, cx)["confirm"].is_null());

            // An app without the command: the dialog opens, and there is nothing to accept.
            v.act(Action::ClearSiteData, w, cx);
            v.act(Action::Accept, w, cx);
            assert_eq!(v.menu, Some(Menu::Confirm));
            v.features = vec!["clear-data".into()];
            for (choice, ..) in SITE_DATA {
                assert_eq!(v.state(w, cx)["confirm"]["may"], true);
                v.act(Action::ClearChoice(choice), w, cx);
            }
            assert_eq!(v.state(w, cx)["confirm"]["may"], false);
            v.act(Action::ClearChoice("caches"), w, cx);
            v.act(Action::Accept, w, cx);
            assert_eq!(v.menu, None);
            v.act(Action::ClearSiteData, w, cx);
        })
        .unwrap();

    // Enter works the focused control of the dialog.
    cx.run_until_parked();
    let before = handle
        .update(&mut cx, |v, w, cx| v.state(w, cx)["confirm"].take())
        .unwrap();
    cx.simulate_keystrokes(handle.into(), "tab enter");
    let after = handle
        .update(&mut cx, |v, w, cx| v.state(w, cx)["confirm"].take())
        .unwrap();
    assert_ne!(before, after);
}
