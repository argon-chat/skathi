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
    shell_of(std::env::temp_dir().join("sk-missing-test-slot"), run)
}

fn shell_of(slot: PathBuf, run: impl FnOnce(&mut Shell)) {
    let mut cx = TestAppContext::build_with_text_system(
        TestDispatcher::new(11),
        None,
        gpui_platform_windows::test_text_system().unwrap(),
    );
    cx.update(sk_elements::init);
    let handle = cx.open_window(size(px(1100.), px(700.)), |w, cx| {
        let (client, _) = Client::connect(slot);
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

fn connected(ui: &mut Shell, pid: u64) {
    let target = Target {
        version: 2,
        features: vec!["stack".into()],
        pid,
        started: None,
        no_debugger: None,
    };
    ui.update(|v, _, cx| v.event(Event::Connected(target), cx));
}
fn texts(ui: &mut Shell) -> Vec<String> {
    ui.update(|v, _, _| v.lines().iter().map(|l| l.text.clone()).collect())
}

#[test]
fn mini_aot_keeps_live_panels_and_explains_the_missing_js_tools() {
    shell(|ui| {
        let why = "Mini AOT does not support the JavaScript debugger.";
        let target = Target {
            version: 2,
            features: vec![sk_devtools_proto::MINI_AOT.into(), "tree-diff".into()],
            no_debugger: Some(why.into()),
            ..Default::default()
        };
        ui.update(|v, _, cx| v.event(Event::Connected(target), cx));
        ui.push(json!({"event":"tree","seq":10,"root":{"id":1,"kind":"root","tag":"root"}}));
        ui.push(logs(0..2));
        ui.act(Action::Panel(1));
        ui.bounds(sk_devtools_proto::MINI_NO_EVAL);
        assert_eq!(texts(ui), ["line 0", "line 1"]);
        ui.update(|v, w, cx| {
            assert!(v.root().is_some());
            assert!(!v.editor.focus_handle(cx).is_focused(w));
            assert!(v.type_text("1+2", w, cx).is_err());
        });
        ui.act(Action::Panel(sources::SOURCES));
        ui.bounds(why);
        ui.act(Action::Panel(4));
        ui.act(Action::Heap(heap::HeapOp::Show(true)));
        ui.act(Action::Heap(heap::HeapOp::Take));
        ui.update(|v, _, _| {
            assert_eq!(
                v.heap_state()["unavailable"],
                sk_devtools_proto::MINI_NO_HEAP
            );
            assert_eq!(v.heap_state()["busy"], false);
            assert!(v.errors[4].is_none());
        });
        ui.act(Action::Panel(5));
        ui.act(Action::Section(4));
        ui.bounds(sk_devtools_proto::MINI_NO_ISOLATES);
        ui.update(|v, _, _| {
            v.tool_reply(&json!({"cmd":"sources"}), &Ok(json!(["worker-1"])));
        });
        ui.bounds(sk_devtools_proto::MINI_NO_ISOLATES);
        ui.bounds("worker-1");
        connected(ui, 2);
        ui.act(Action::Panel(1));
        ui.update(|v, w, cx| {
            assert!(!v.mini_aot());
            assert!(v.heap_state()["unavailable"].is_null());
            assert!(v.type_text("1+2", w, cx).is_ok());
        });
    });
}

#[test]
fn groups_fold_by_source_and_searching_looks_inside_them() {
    shell(|ui| {
        ui.act(Action::Panel(1));
        let line = |seq: u64, text: &str, depth: u32, group: Option<&str>, source: &str| json!({"seq":seq,"at":0,"kind":"log","text":text,"depth":depth,"group":group,"source":source});
        ui.push(json!({"event":"logs","entries":[
            line(0, "outer", 0, Some("open"), "main"),
            line(1, "inner", 1, Some("collapsed"), "main"),
            line(2, "deep", 2, None, "main"),
            line(3, "worker", 3, None, "worker"),
            line(4, "beside", 1, None, "main"),
            line(5, "after", 0, None, "main"),
        ]}));
        assert_eq!(texts(ui), ["outer", "inner", "worker", "beside", "after"]);
        ui.act(Action::Log(LogOp::Group(1)));
        assert_eq!(texts(ui).len(), 6);
        ui.act(Action::Log(LogOp::Group(0)));
        assert_eq!(texts(ui), ["outer", "worker", "after"]);
        ui.update(|v, _, _| v.filter = "deep".into());
        assert_eq!(texts(ui), ["deep"]);
    });
}

#[test]
fn a_table_sorts_by_value_and_keeps_missing_cells_last() {
    let cell = |kind: &str, text: &str| json!({"kind":kind,"text":text});
    let row = |index: &str, value: Value| json!({"index":index,"cells":[value]});
    let table = serde_json::from_value(json!({"columns":["n"],"total":4,"rows":[
        row("0", cell("number", "10")), row("1", Value::Null),
        row("2", cell("number", "9")), row("3", cell("string", "a")),
    ]}))
    .unwrap();
    let order = |sort| -> Vec<String> {
        let rows = logs::sorted(&table, sort);
        rows.iter().map(|i| i.to_string()).collect()
    };
    assert_eq!(order(None), ["0", "1", "2", "3"]);
    assert_eq!(order(Some((1, false))), ["2", "0", "3", "1"]);
    assert_eq!(order(Some((1, true))), ["3", "0", "2", "1"]);
    assert_eq!(order(Some((0, true))), ["3", "2", "1", "0"]);
}

#[test]
fn a_large_table_draws_only_what_is_on_screen() {
    shell(|ui| {
        ui.act(Action::Panel(1));
        let cell = |text: String| json!({"kind":"string","text":text});
        let rows: Vec<Value> = (0..1000)
            .map(|r| {
                let cells: Vec<_> = (0..64).map(|c| cell(format!("cell {r}/{c}"))).collect();
                json!({"index":r.to_string(),"cells":cells})
            })
            .collect();
        let columns: Vec<_> = (0..64).map(|c| format!("c{c}")).collect();
        let table = json!({"columns":columns,"rows":rows,"total":5000});
        ui.push(json!({"event":"logs","entries":[
            {"seq":0,"at":0,"kind":"log","text":"","depth":0,"table":table},
        ]}));
        let drawn = |ui: &mut Shell| {
            let texts = ui.update(|v, _, _| v.texts.clone());
            let n = texts
                .borrow()
                .shown()
                .filter(|t| t.starts_with("cell "))
                .count();
            n
        };
        assert_eq!(drawn(ui), 200);
        ui.act(Action::Log(LogOp::Rows(0)));
        let started = std::time::Instant::now();
        let all = drawn(ui);
        println!("{all} cells in {:?}", started.elapsed());
        assert!(all > 200 && all <= 64 * 30, "{all}");
        ui.act(Action::Log(LogOp::Sort(0, 0)));
        ui.act(Action::Log(LogOp::Sort(0, 0)));
        ui.bounds("cell 999/0");
    });
}

#[test]
fn a_reopened_inspector_keeps_lines_the_app_no_longer_has() {
    let slot = std::env::temp_dir().join(format!("sk-reopened-{}", std::process::id()));
    std::fs::create_dir_all(&slot).unwrap();
    std::fs::write(slot.join("manifest.json"), "{}").unwrap();
    shell_of(slot.clone(), |ui| {
        let target = || Target {
            version: 2,
            features: vec![],
            pid: 1,
            started: Some(77),
            no_debugger: None,
        };
        let connect = |ui: &mut Shell| {
            ui.update(|v, _, cx| {
                v.model = Default::default();
                v.logs = Default::default();
                v.event(Event::Connected(target()), cx)
            })
        };
        ui.update(|v, _, _| v.preserve_log(true));
        connect(ui);
        ui.push(logs(0..600));
        connect(ui);
        ui.push(logs(300..610));
        let shown = texts(ui);
        assert_eq!(shown.len(), 610);
        assert_eq!(
            (shown[0].as_str(), shown[609].as_str()),
            ("line 0", "line 609")
        );
        connect(ui);
        assert_eq!(texts(ui), shown);
        ui.update(|v, _, _| v.preserve_log(false));
    });
    std::fs::remove_dir_all(slot).unwrap();
}

#[test]
fn a_stack_frame_opens_its_source() {
    shell(|ui| {
        connected(ui, 1);
        ui.act(Action::Panel(1));
        let stack = "save@sk://dev/1/src/App.vue:9:3\nforEach@[native code]";
        ui.push(json!({"event":"logs","entries":[
            {"seq":0,"at":0,"kind":"error","text":format!("Error: no\n{stack}"),"depth":0}
        ]}));
        ui.bounds("src/App.vue:9:3");
        ui.update(|v, _, cx| {
            let place = json!({"file":"C:/my app/src/App.vue","line":4,"column":2});
            let frames = json!([
                {"function":"save","url":"sk://dev/1/src/App.vue","line":9,"column":3,"original":place},
                {"function":"forEach","internal":true},
            ]);
            let request = json!({"cmd":"stack","text":stack});
            let result = Ok(json!({"frames":frames}));
            v.event(Event::Reply { request, result }, cx)
        });
        let link = ui.bounds("src/App.vue:4:2").center();
        ui.cx.simulate_click(link, Default::default());
        assert_eq!(
            ui.cx.opened_url().as_deref(),
            Some("vscode://file/C:/my%20app/src/App.vue:4:2")
        );
    });
}

#[test]
fn a_preserved_log_outlives_the_app_and_a_plain_one_does_not() {
    shell(|ui| {
        for preserve in [false, true] {
            ui.act(Action::Clear);
            ui.update(|v, _, _| v.preserve_log(preserve));
            connected(ui, 1);
            ui.push(logs(0..2));
            ui.update(|v, _, _| v.log("input", "1".into()));
            let shown = texts(ui);
            connected(ui, 1);
            ui.push(logs(0..2));
            if preserve {
                assert_eq!(texts(ui), shown);
            }
            connected(ui, 2);
            ui.push(logs(0..1));
            let after = texts(ui);
            if preserve {
                assert_eq!(after[..3], shown[..]);
                assert_eq!(after.len(), 5);
            } else {
                assert_eq!(after, ["line 0"]);
            }
        }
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
fn messages_arrive_in_parts_and_an_archive_stands_in_for_the_app() {
    shell(|ui| {
        ui.update(|v, _, _| v.target.features = vec!["net-frames".into()]);
        ui.act(Action::Panel(2));
        ui.push(json!({"event":"net","entries":[
            {"seq":1,"kind":"ws","url":"ws://host/live","at":1,"ms":2}]}));
        ui.act(Action::Send(json!({"cmd":"net_detail","seq":1})));
        ui.act(Action::NetTab(traffic::FRAMES));
        let frame = |n: u64, sent: bool| {
            let body =
                json!({"encoding":"utf8","data":format!("m{n}"),"stored":2,"truncated":false});
            json!({"n":n,"sent":sent,"at":n,"size":2,"text":true,"body":body})
        };
        let mut answer = |since: u64, frames: Vec<Value>, next: u64| {
            let request = json!({"cmd":"net_frames","seq":1,"since":since});
            let result = Ok(json!({"frames":frames,"next":next,"dropped":0}));
            ui.update(|v, _, cx| {
                v.event(Event::Reply { request, result }, cx);
                v.traffic_state()["frames"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| tools::text(&f["text"]))
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(answer(0, vec![frame(1, true)], 2), ["m1"]);
        assert_eq!(answer(0, vec![frame(1, true)], 2), ["m1"], "a late answer");
        assert_eq!(answer(2, vec![frame(2, false)], 3), ["m1", "m2"]);

        let har = json!({"log":{"entries":[{
            "startedDateTime":"2026-01-02T03:04:05Z","time":5,
            "request":{"method":"GET","url":"https://a.test/i"},
            "response":{"status":200,"content":{"mimeType":"text/plain","text":"hello"}},
        }]}});
        ui.update(|v, _, _| {
            v.show_archive("a.har".into(), sk_devtools_proto::har::import(&har));
            assert_eq!(v.tools.detail, None);
            assert_eq!(v.network_rows()[0].url, "https://a.test/i");
        });
        ui.act(Action::Send(json!({"cmd":"net_detail","seq":1})));
        ui.act(Action::NetTab(3));
        ui.bounds("hello");
        ui.act(Action::Net(NetOp::Live));
        ui.update(|v, _, _| {
            v.show_archive("b.har".into(), Err("bad".into()));
            assert_eq!(v.network_rows()[0].url, "ws://host/live");
            assert!(v.errors[2].is_some());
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
            ..Default::default()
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
        connected(ui, 1);
        ui.act(take());
        assert!(busy(ui));
        event(ui, offline());
        assert!(!busy(ui));
        ui.act(take());
        assert!(!busy(ui));

        connected(ui, 1);
        ui.act(take());
        assert!(busy(ui));
        connected(ui, 1);
        assert!(!busy(ui));
    });
}

#[test]
fn an_overlay_switched_twice_before_a_reply_is_off() {
    shell(|ui| {
        connected(ui, 1);
        ui.update(|v, _, _| v.target.features.push("rendering".into()));
        let paint = |ui: &mut Shell| ui.update(|v, _, _| v.tools.get("rendering")["paint"] == true);
        let reply = |ui: &mut Shell, request: Value, paint: bool| {
            let result = Ok(json!({"paint": paint}));
            ui.update(|v, _, cx| v.event(Event::Reply { request, result }, cx))
        };
        let set = |on: bool| json!({"cmd":"rendering","paint":on});
        ui.act(Action::Overlay("paint"));
        assert!(paint(ui));
        // Asked before the switch, or by it: neither knows the second one.
        reply(ui, json!({"cmd":"rendering"}), false);
        assert!(paint(ui));
        ui.act(Action::Overlay("paint"));
        assert!(!paint(ui));
        reply(ui, set(true), true);
        assert!(!paint(ui));
        reply(ui, set(false), false);
        assert!(!paint(ui));
        reply(ui, json!({"cmd":"rendering"}), true);
        assert!(paint(ui));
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
                    ..Default::default()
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
            v.target.features = vec!["clear-data".into()];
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

    // Back from the end: Clear, Cancel, and the last checkbox, which Enter unticks.
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), "shift-tab shift-tab shift-tab enter");
    handle
        .update(&mut cx, |v, w, cx| {
            assert_eq!(v.menu, Some(Menu::Confirm));
            let request = v.state(w, cx)["confirm"]["request"].take();
            assert_eq!(request["permissions"], false);
            assert_eq!(request["caches"], true);
        })
        .unwrap();
}

fn debugged(ui: &mut Shell) {
    let target = Target {
        version: 2,
        features: vec!["debug".into()],
        ..Default::default()
    };
    ui.update(|v, _, cx| v.event(Event::Connected(target), cx));
    ui.push(json!({"event":"debug","type":"state","context":"main","attached":false,"paused":null,"exceptions":"none","breakpoints":[]}));
    ui.act(Action::Panel(sources::SOURCES));
}
fn pauses(ui: &mut Shell, pause: u64) {
    ui.push(json!({
        "event":"debug","type":"paused","context":"main","pause":pause,"reason":"breakpoint","function":"f",
        "place":{"script":4,"url":"sk://dev/1/src/a.ts","module":"src/a.ts","line":3,"column":1},
    }));
}
fn answer(ui: &mut Shell, request: Value, result: Value) {
    let result = sk_devtools_client::reply(result);
    ui.update(|v, _, cx| v.event(Event::Reply { request, result }, cx))
}
fn sources_of(ui: &mut Shell) -> Value {
    ui.update(|v, w, cx| v.state(w, cx)["sources"].take())
}

#[test]
fn replies_about_an_earlier_pause_or_a_removed_breakpoint_change_nothing() {
    shell(|ui| {
        debugged(ui);
        pauses(ui, 1);
        assert_eq!(sources_of(ui)["open"]["file"], "src/a.ts");
        let stack = |pause: u64, name: &str| json!({"ok":true,"data":{"pause":pause,"selected":0,"total":1,"frames":[{"frame":0,"function":name,"place":null}]}});
        let asked = |pause: u64| json!({"cmd":"debug","context":"main","op":"stack","pause":pause});
        answer(ui, asked(1), stack(1, "first"));
        ui.push(json!({"event":"debug","type":"resumed","context":"main","pause":1}));
        assert_eq!(sources_of(ui)["paused"], Value::Null);
        pauses(ui, 2);
        answer(ui, asked(1), stack(1, "first"));
        assert_eq!(sources_of(ui)["frames"], json!([]));
        answer(ui, asked(2), stack(2, "second"));
        assert_eq!(sources_of(ui)["frames"][0]["function"], "second");

        // Set, removed and set again before the app answers the first time.
        for _ in 0..3 {
            ui.act(Action::Debug(sources::SourceOp::Toggle(9)));
        }
        let set = |number: u64, line: u32| {
            json!({"ok":true,"data":{
                "breakpoint":number,"session":"connection","url":"src/a.ts","line":line,
                "places":[{"script":4,"url":"sk://dev/1/src/a.ts","module":"src/a.ts","line":line,"column":1}],
            }})
        };
        let asked = |local: u64| json!({"cmd":"debug","op":"break","url":"src/a.ts","local":local});
        answer(ui, asked(1), set(5, 9));
        assert_eq!(sources_of(ui)["breakpoints"][0]["set"], false);
        // The line has no code, so it stops in a later one, which is the one to click then.
        answer(ui, asked(2), set(6, 11));
        assert_eq!(sources_of(ui)["breakpoints"][0]["shown"], 11);
        ui.act(Action::Debug(sources::SourceOp::Toggle(11)));
        assert_eq!(sources_of(ui)["breakpoints"], json!([]));
    });
}

#[test]
fn a_pause_of_one_context_takes_no_answers_about_another_and_hides_none() {
    shell(|ui| {
        debugged(ui);
        let contexts = |names: &[&str]| {
            let all: Vec<Value> = names.iter().map(|name| json!({"context":name})).collect();
            json!({"event":"debug","type":"contexts","contexts":all})
        };
        let paused = |context: &str| {
            json!({
                "event":"debug","type":"paused","context":context,"pause":1,"reason":"breakpoint","function":"f",
                "place":{"context":context,"script":4,"url":"sk://dev/1/src/a.ts","module":"src/a.ts","line":3,"column":1},
            })
        };
        let resumed =
            |context: &str| json!({"event":"debug","type":"resumed","context":context,"pause":1});
        let answers = |ui: &mut Shell, context: &str| {
            let frames = json!([{"frame":0,"function":context,"place":null}]);
            let stack =
                json!({"ok":true,"data":{"pause":1,"selected":0,"total":1,"frames":frames}});
            answer(
                ui,
                json!({"cmd":"debug","context":context,"op":"stack","pause":1}),
                stack,
            )
        };
        let top = |ui: &mut Shell| sources_of(ui).pointer("/frames/0/function").cloned();

        ui.push(contexts(&["main", "worker:1", "worker:2"]));
        ui.push(paused("worker:1"));
        ui.push(paused("main"));
        assert_eq!(sources_of(ui)["context"], "worker:1");
        answers(ui, "main");
        assert_eq!(top(ui), None);
        answers(ui, "worker:1");
        assert_eq!(top(ui), Some(json!("worker:1")));

        // The one that still stands comes on screen, and a worker that is gone leaves it.
        ui.push(resumed("worker:1"));
        assert_eq!(sources_of(ui)["context"], "main");
        assert_eq!(top(ui), None);
        ui.push(resumed("main"));
        ui.push(paused("worker:2"));
        assert_eq!(sources_of(ui)["context"], "worker:2");
        ui.push(contexts(&["main", "worker:1"]));
        let now = sources_of(ui);
        assert_eq!(
            (&now["context"], &now["paused"]),
            (&json!("main"), &Value::Null)
        );

        // Left while a step is on its way, it is no longer paused.
        ui.push(paused("main"));
        ui.act(Action::Debug(sources::SourceOp::Step("over")));
        ui.push(resumed("main"));
        ui.act(Action::Debug(sources::SourceOp::Context("worker:1".into())));
        assert_eq!(sources_of(ui)["contexts"][0]["paused"], false);
    });
}

#[test]
fn a_step_that_took_long_ends_no_later_pause_of_the_same_number() {
    shell(|ui| {
        debugged(ui);
        let resumed =
            |pause: u64| json!({"event":"debug","type":"resumed","context":"main","pause":pause});
        pauses(ui, 1);
        ui.act(Action::Debug(sources::SourceOp::Step("over")));
        ui.push(resumed(1));
        pauses(ui, 2);
        ui.push(resumed(2));
        assert_eq!(sources_of(ui)["paused"], Value::Null);
        pauses(ui, 1);
        ui.cx
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        assert_eq!(sources_of(ui)["paused"]["pause"], 1);

        ui.act(Action::Debug(sources::SourceOp::Step("over")));
        ui.push(resumed(1));
        ui.cx
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        assert_eq!(sources_of(ui)["paused"], Value::Null);
    });
}

/// Shows a file of a hundred lines in Sources.
#[test]
fn a_breakpoint_at_an_element_ends_with_it_and_a_late_answer_revives_none() {
    shell(|ui| {
        debugged(ui);
        let set = |ui: &mut Shell, number: u64| {
            ui.act(Action::Debug(sources::SourceOp::Element(4, "removal")));
            let local = ui.update(|v, _, _| v.sources.last_element());
            let request = json!({"cmd":"debug","op":"break","node":4,"on":"removal","local":local});
            let reply = json!({"ok":true,"data":{
                "breakpoint":number,"session":"connection","node":4,"label":"b.x","on":"removal",
            }});
            (local, request, reply)
        };
        let (_, request, reply) = set(ui, 1);
        answer(ui, request, reply);
        assert_eq!(sources_of(ui)["elements"][0]["label"], "b.x");
        ui.push(json!({
            "event":"debug","type":"state","context":"main","attached":true,"paused":null,
            "exceptions":"none","breakpoints":[],"domBreakpoints":[{
                "breakpoint":1,"session":"connection","node":4,"label":"b.x","on":"removal","note":"gone",
            }],
        }));
        let now = sources_of(ui);
        assert_eq!(now["elements"][0]["active"], false);
        assert_eq!(now["elements"][0]["problem"], "Gone.");
        // Nothing else needs the debugger.
        assert_eq!(now["on"], false);

        let (local, request, reply) = set(ui, 2);
        ui.act(Action::Debug(sources::SourceOp::Remove(local)));
        answer(ui, request, reply);
        assert_eq!(sources_of(ui)["elements"].as_array().unwrap().len(), 1);
    });
}

#[test]
fn a_list_of_breakpoints_that_almost_fits_is_shown_whole() {
    shell(|ui| {
        debugged(ui);
        pauses(ui, 1);
        let hidden = |ui: &mut Shell, count: u32| {
            for node in 0..count {
                ui.act(Action::Debug(sources::SourceOp::Element(node, "removal")));
            }
            ui.cx.run_until_parked();
            ui.update(|v, _, _| v.scrolls.get("breakpoints").max_offset().y)
        };
        assert_eq!(hidden(ui, 4), px(0.));
        assert!(hidden(ui, 10) > px(48.));
    });
}

#[test]
fn a_key_of_the_element_menu_is_not_taken_from_a_field_or_selected_text() {
    shell(|ui| {
        let root = json!({"id":1,"kind":"element","tag":"root","children":[
            {"id":2,"kind":"element","tag":"main"},
        ]});
        ui.push(json!({"event":"tree","seq":10,"root":root}));
        ui.act(Action::Select(1));
        ui.cx.simulate_keystrokes("f2");
        ui.update(|v, _, _| assert_eq!(v.menu, None));
        ui.act(Action::Select(2));
        ui.act(Action::Menu(Menu::Context));
        ui.cx.simulate_keystrokes("f2");
        ui.update(|v, _, _| {
            assert_eq!(v.menu, Some(Menu::Value));
            v.tools.prompt = None;
        });
        // The field of the prompt has the focus.
        ui.cx.simulate_keystrokes("f2 delete");
        ui.update(|v, _, _| {
            assert!(v.tools.prompt.is_none());
            assert!(v.context_key("ctrl+c").is_some());
            v.log("log", "line".into());
            v.selection.select(0, false);
            assert!(v.context_key("ctrl+c").is_none());
        });
    });
}

fn shows(ui: &mut Shell, file: &str) {
    let text = vec!["code();"; 100].join("\n");
    let source = json!({"script":4,"url":file,"module":file,"line":1,"lines":100,"text":text});
    let asked = json!({"cmd":"debug","context":"main","op":"source","for":file,"url":file});
    answer(ui, asked, json!({"ok":true,"data":source}));
}

#[test]
fn the_box_at_a_line_keeps_its_line_and_its_text_while_the_app_pauses() {
    shell(|ui| {
        debugged(ui);
        pauses(ui, 1);
        shows(ui, "src/a.ts");
        ui.act(Action::Debug(sources::SourceOp::Edit(90, false)));
        ui.update(|v, w, cx| v.type_text("n > 1", w, cx).unwrap());
        let window = size(px(1100.), px(700.));
        ui.update(|v, _, _| {
            let view = v.scrolls.find("code").unwrap();
            let line = view.bounds().top() + view.offset().y + px(89. * 18.);
            assert!(line > view.bounds().top() && line + px(18.) < view.bounds().bottom());
            let (.., place) = v.at_line(90, window).unwrap();
            assert!(place.is_ok_and(|top| px(top) >= line + px(18.)));
            let low = 90 + (f32::from(view.bounds().bottom() - line) / 18.) as u32 - 1;
            let (.., place) = v.at_line(low, window).unwrap();
            assert!(place.is_err(), "no room below");
        });

        ui.push(json!({"event":"debug","type":"resumed","context":"main","pause":1}));
        ui.push(json!({
            "event":"debug","type":"paused","context":"main","pause":2,"reason":"breakpoint","function":"g",
            "place":{"script":5,"url":"sk://dev/1/src/b.ts","module":"src/b.ts","line":3,"column":1},
        }));
        ui.update(|v, w, cx| {
            let state = v.state(w, cx);
            assert_eq!(state["field"], "n > 1");
            assert_eq!(state["sources"]["open"]["file"], "src/a.ts");
            assert_eq!(v.breakpoint_prompt(), Some(90));
        });
        ui.act(Action::Escape);
        assert_eq!(sources_of(ui)["open"]["file"], "src/b.ts");
    });
}

#[test]
fn the_source_of_a_context_that_was_left_does_not_replace_the_one_on_screen() {
    shell(|ui| {
        debugged(ui);
        let names = json!([{"context":"main"},{"context":"worker:1"}]);
        ui.push(json!({"event":"debug","type":"contexts","contexts":names}));
        pauses(ui, 1);
        shows(ui, "src/a.ts");
        let source = |context: &str, lines: u32| {
            let text = vec!["code();"; lines as usize].join("\n");
            let asked = json!({"cmd":"debug","context":context,"op":"source","for":"src/a.ts","url":"src/a.ts"});
            let source = json!({"script":4,"url":"src/a.ts","module":"src/a.ts","line":1,"lines":lines,"text":text});
            (asked, json!({"ok":true,"data":source}))
        };
        ui.act(Action::Debug(sources::SourceOp::Context("worker:1".into())));
        let open = json!({"op":"open","file":"src/a.ts"});
        let open = ui.update(|v, _, _| v.source_action(&open).unwrap());
        ui.act(Action::Debug(open));
        for (context, lines) in [("worker:1", 7), ("main", 9)] {
            let (asked, result) = source(context, lines);
            answer(ui, asked, result);
        }
        assert_eq!(sources_of(ui)["open"]["lines"], 7);
    });
}

#[test]
fn a_watch_has_the_value_of_the_selected_call_in_this_pause_only() {
    shell(|ui| {
        debugged(ui);
        ui.act(Action::Debug(sources::SourceOp::Watch(None)));
        ui.update(|v, w, cx| v.type_text("n", w, cx).unwrap());
        ui.cx.simulate_keystrokes("enter");
        let watch = |ui: &mut Shell| sources_of(ui)["watches"][0].take();
        assert_eq!(watch(ui)["values"][0]["text"], "");

        pauses(ui, 1);
        let frames = json!([{"frame":0,"function":"f","place":null},{"frame":1,"function":"g","place":null}]);
        let stack = |selected: u32| json!({"ok":true,"data":{"pause":1,"selected":selected,"total":2,"frames":frames}});
        let asked = |frame: u32| json!({"cmd":"debug","context":"main","op":"eval","pause":1,"frame":frame,"watch":1});
        let came_to = |frame: u32, text: &str, threw: bool| json!({"ok":true,"data":{"pause":1,"frame":frame,"threw":threw,"result":{"type":"number","text":text}}});
        answer(
            ui,
            json!({"cmd":"debug","context":"main","op":"stack","pause":1}),
            stack(0),
        );
        answer(ui, asked(0), came_to(0, "7", false));
        assert_eq!(watch(ui)["values"][0]["text"], "7");
        answer(
            ui,
            json!({"cmd":"debug","context":"main","op":"select","pause":1}),
            stack(1),
        );
        answer(ui, asked(0), came_to(0, "8", false));
        assert_eq!(watch(ui)["values"][0]["text"], "7");
        answer(ui, asked(1), came_to(1, "Can't find variable: n", true));
        assert_eq!(watch(ui)["error"], "Can't find variable: n");
        ui.update(|v, _, _| assert!(v.errors.iter().all(Option::is_none)));

        ui.push(json!({"event":"debug","type":"resumed","context":"main","pause":1}));
        assert_eq!(watch(ui)["values"][0]["text"], "");
        ui.act(Action::Debug(sources::SourceOp::Watch(Some(1))));
        ui.update(|v, w, cx| v.write_watch("", w, cx));
        ui.cx.simulate_keystrokes("enter");
        assert_eq!(sources_of(ui)["watches"], json!([]));
    });
}

#[test]
fn a_pause_neither_empties_a_panel_nor_loses_what_it_interrupted() {
    shell(|ui| {
        debugged(ui);
        let list = json!({"cmd":"storage","area":"local","op":"list"});
        let rows = json!({"entries":[{"key":"a","value":"b"}]});
        answer(ui, list.clone(), json!({"ok":true,"data":rows}));
        pauses(ui, 1);
        let refused = json!({"ok":false,"error":"paused","unavailable":true,"paused":1});
        answer(ui, list, refused);
        ui.update(|v, _, _| {
            assert_eq!(*v.tools.get("local"), rows);
            assert!(v.errors.iter().all(Option::is_none));
        });

        let eval = json!({"cmd":"eval","js":"f()","source":""});
        let pending =
            json!({"ok":false,"error":"paused","unavailable":true,"paused":1,"pending":true});
        answer(ui, eval, pending);
        assert!(texts(ui).is_empty());
        ui.push(json!({
            "event":"debug","type":"finished","context":"main","pause":1,"command":"eval",
            "reply":{"ok":true,"data":{"type":"number","value":41}},
        }));
        assert_eq!(texts(ui), ["41"]);
    });
}
