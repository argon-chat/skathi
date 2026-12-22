use super::*;
use gpui::{TestAppContext, TestDispatcher};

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
            let key = json!({"type":"Array","preview":"Array(3)","truncated":false,"children":[
                part("0", "String", "a"), part("1", "Date", "Date(5)"), part("2", "Binary", "00ff")]});
            let menu = v.record_menu("db", "store", &json!({"primaryKey":key,"value":{"type":"Map","preview":"Map(1)"}}));
            let [(_, delete)] = &menu[..] else {
                panic!("{menu:?}")
            };
            v.act(delete.clone(), w, cx);
            let confirm = v.state(w, cx)["confirm"].take();
            assert_eq!(confirm["request"]["op"], "remove");
            assert_eq!(
                serde_json::from_str::<Value>(confirm["request"]["key"].as_str().unwrap()).unwrap(),
                json!(["a", {"date":5.0}, {"binary":"00ff"}])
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
        })
        .unwrap();
}
