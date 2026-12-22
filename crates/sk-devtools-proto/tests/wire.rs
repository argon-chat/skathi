use sk_devtools_proto::{
    reply::Point,
    request::{self, Call, Schedule},
    to_wire, Command, Reply, Request, COMMANDS,
};

macro_rules! reply {
    ($name:ident, $ty:ident, $($data:literal),+ $(,)?) => {
        #[test]
        fn $name() {
            $(
                let data: <request::$ty as Call>::Data = serde_json::from_str($data).unwrap();
                assert_eq!(to_wire(&Reply::Success {ok:true, data}),concat!(r#"{"ok":true,"data":"#, $data, "}"));
            )+
        }
    };
}

reply!(ping, Ping, r#"{"pid":7,"root":1,"entryError":null}"#);
reply!(
    query,
    Query,
    r#"{"count":1,"nodes":[{"id":2,"tag":"div","classes":[],"text":"","bounds":null,"scopes":[],"groupAnchor":true}]}"#,
    r#"{"count":1,"ids":[2],"warnings":["warning"]}"#
);
reply!(text, Text, r#"{"id":2,"text":"x","source":"input-widget"}"#);
reply!(
    tree,
    Tree,
    r#"{"id":1,"kind":"element","tag":"div","bounds":null,"children":[{"id":2,"kind":"text","tag":"","text":"x","bounds":null}]}"#
);
reply!(
    styles,
    Styles,
    r#"{"id":3,"hovered":false,"paintedTextLines":[],"computed":{"base":["color: red"]}}"#
);
reply!(
    rules,
    Rules,
    r#"{"id":1,"count":1,"rules":[{"selector":"div","specificity":1,"order":0,"state":"base","declarations":[{"property":"color","value":"red","important":true}]}]}"#
);
reply!(
    highlight,
    Highlight,
    r#"{"id":1,"bounds":null,"painted":false}"#,
    r#"{"cleared":true}"#
);
reply!(
    pick,
    Pick,
    r#"{"x":1.5,"y":3,"insideWindow":true,"window":9,"viewport":{"w":800,"h":600},"path":[2],"node":{"id":2,"gone":true}}"#,
    r#"{"generation":1,"active":true,"selected":false,"cancelled":false,"x":0,"y":0,"insideWindow":false,"path":[],"node":null}"#
);
reply!(
    click,
    Click,
    r#"{"id":2,"at":{"x":1,"y":2},"defaultPrevented":false}"#
);
reply!(focus, Focus, r#"{"id":1}"#);
reply!(type_text, Type, r#"{"node":3,"delivered":2,"value":"hi"}"#);
reply!(ime, Ime, r#"{"node":3,"value":null}"#);
reply!(
    key,
    Key,
    r#"{"delivered":1}"#,
    r#"{"node":1,"delivered":1,"value":null}"#
);
reply!(drag_files, DragFiles, r#"{"dropEffect":"copy"}"#);
reply!(
    drag_document,
    DragDocument,
    "true",
    r#"{"dropEffect":"move"}"#
);
reply!(
    mouse,
    Mouse,
    r#"{"x":5,"y":7,"kind":"up","focused":null}"#,
    "null"
);
reply!(mouse_pressure, MousePressure, "true");
reply!(pen, Pen, r#"{"x":2,"y":3,"kind":"down"}"#);
reply!(touch, Touch, r#"{"x":1,"y":2,"kind":"start","id":9}"#);
reply!(scroll, Scroll, r#"{"id":7,"scrollLeft":1,"scrollTop":2}"#);
reply!(wheel, Wheel, r#"{"x":1,"y":2,"dx":0,"dy":-3}"#);
reply!(pinch, Pinch, r#"{"x":1,"y":2,"defaultPrevented":true}"#);
reply!(
    eval,
    Eval,
    r#"{"value":null,"type":"undefined"}"#,
    r#"{"exception":"Error: x","stack":""}"#
);
reply!(
    logs,
    Logs,
    r#"{"entries":[{"seq":5,"at":11,"kind":"info","text":"hi","styles":null}],"next":6,"status":null,"dropped":1}"#
);
reply!(
    screenshot,
    Screenshot,
    r#"{"path":"file.png","width":50,"height":40,"hwnd":"0x7","backend":"render_to_image","clientX":0,"clientY":0,"scale":1.25}"#
);
reply!(
    windows,
    Windows,
    r#"{"windows":[{"id":1,"kind":"main","title":"A","root":2,"viewport":{"w":3,"h":4},"scale":1,"focused":true,"hovered":false,"screen":{"x":10,"y":0,"w":3,"h":4}}],"pid":1,"inspectors":[{"window":null,"pid":2}]}"#
);
reply!(
    perf,
    Perf,
    r#"{"frames":1,"processReplies":0,"processReplyFrames":0,"maxProcessReplyFrames":0,"uptimeMs":9,"bootMs":null,"bootJs":[],"avgMs":1,"p50Ms":1,"p95Ms":1,"maxMs":1,"fps":60,"budgetMs":null,"samples":[1],"work":[1],"flags":[0],"workP50Ms":1,"workP95Ms":1,"workMaxMs":1,"pacedShare":0,"drewShare":0,"throttledShare":0,"idle":null,"nodes":1,"builds":1,"presents":1,"containerRelayouts":0,"containersMoved":0,"scrollChain":0,"windows":1,"phases":false}"#
);
reply!(
    mem,
    Mem,
    r#"{"supported":false,"reason":"the memory breakdown reads Windows process counters; it has no port to this OS yet"}"#
);
reply!(
    trace,
    Trace,
    r#"{"started":true,"startEpochMs":1}"#,
    r#"{"sessionId":2,"recording":true,"total":0,"offset":0,"nextOffset":null,"frames":[]}"#
);
reply!(capture_heartbeat, CaptureHeartbeat, r#"{"renewed":true}"#);
reply!(
    net,
    Net,
    r#"{"entries":[{"seq":1,"kind":"reload","url":"","at":10,"cause":"reload"}],"next":2,"dropped":0,"pool":{"h1":1,"h2":0,"requests":3,"reused":2,"retries":0}}"#
);
reply!(
    net_detail,
    NetDetail,
    r#"{"entry":{"seq":1,"kind":"fetch","url":"x"},"rid":2,"seqs":[1],"request":{"body":null},"response":{"body":null},"limits":{"bodyCap":262144,"budget":12582912,"used":0,"evicted":0}}"#
);
reply!(
    net_cache,
    NetCache,
    "null",
    r#"{"freed":1,"now":null}"#,
    r#"{"dir":"cache","maxMB":8,"entries":1,"MB":1,"writable":true,"sealed":false,"hits":1,"revalidated":2,"stored":3,"misses":1,"bypassed":0,"evicted":0,"errors":0}"#
);
reply!(
    storage,
    Storage,
    r#"{"area":"local","length":1,"entries":[{"key":"k","value":"\\ud800"}]}"#
);
reply!(
    indexeddb,
    IndexedDb,
    r#"{"available":false,"backend":"IndexedDB is not enabled in this build","databases":[]}"#,
    r#"{"available":true,"records":[],"nextCursor":null,"hasMore":false,"scanned":0,"truncated":false,"searchScope":"Key and bounded structured-clone preview; Blob bodies are not searched"}"#
);
reply!(
    allocations,
    Allocations,
    r#"{"available":true,"session":1,"recording":true,"startedAtMs":1,"elapsedMs":5,"sampleEvery":1,"maxEvents":1024,"capturedEvents":2,"droppedEvents":0,"complete":true,"coverage":{"rust":"rust","js":"js","jsc":"jsc","native":"native","sites":"sites","allocatorObserved":true,"bufferBytes":100},"totals":{"allocatedBytes":16,"freedBytes":16,"allocations":1,"frees":1,"liveBytes":0,"liveBlocks":0,"netBytes":0},"heap":null,"rows":[],"matchedRows":0,"truncated":false}"#
);
reply!(
    dialog,
    Dialog,
    r#"{"id":9,"chose":"Allow"}"#,
    r#"{"id":10,"cancelled":true}"#
);
reply!(
    isolates,
    Isolates,
    r#"[{"id":1,"name":"vm","level":"vm","state":"lingering","limits":{}}]"#
);
reply!(
    permissions,
    Permissions,
    r#"{"states":[{"name":"microphone","state":"prompt","prompts":true}],"decisions":[],"file":null,"package":null,"isolates":[]}"#
);
reply!(
    power,
    Power,
    r#"{"scheme":"balanced","pressure":"nominal","onBattery":false,"holds":[],"schemeOverride":null,"pressureOverride":null}"#
);
reply!(media, Media, "true");
reply!(
    effects,
    Effects,
    r#"{"manifests":[],"loaded":[],"nodes":[]}"#,
    r#"[{"effect":"frost","time":1,"quality":null}]"#
);
reply!(
    raise,
    Raise,
    r#"{"raised":true}"#,
    r#"{"raised":false,"why":"SK_WINDOW_FOCUS=never"}"#
);

#[test]
fn command_table_matches_dispatch() {
    for spec in COMMANDS {
        for name in std::iter::once(&spec.name).chain(spec.aliases) {
            let req: Request =
                serde_json::from_value(serde_json::json!({"cmd":name,"token":"t","window":3}))
                    .unwrap();
            assert_eq!(req.command.metadata().name, spec.name);
            assert_eq!(req.command.schedule(), spec.schedule);
            assert_eq!(serde_json::to_value(req).unwrap()["cmd"], spec.name);
        }
    }
    let req: Request = serde_json::from_str(r#"{"cmd":"permissions","op":"reset"}"#).unwrap();
    assert_eq!(req.command.schedule(), Schedule::Pump);
    let req: Request =
        serde_json::from_str(r#"{"cmd":"query","selector":1,"ids":true,"quiet":"true"}"#).unwrap();
    let Command::Query(args) = req.command else {
        panic!()
    };
    assert_eq!(
        (args.selector, args.ids, args.quiet),
        (None, Some(true), None)
    );
}

#[test]
fn number_and_string_spelling() {
    assert_eq!(
        to_wire(&Point { x: 0.1, y: -0.0 }),
        r#"{"x":0.10000000149011612,"y":0}"#
    );
    assert_eq!(
        to_wire(&Reply::<()>::Error {
            ok: false,
            error: "\u{8}\u{c}".into(),
            unavailable: false,
            paused: None,
            pending: false,
        }),
        r#"{"ok":false,"error":"\u0008\u000c"}"#
    );
}

#[test]
fn a_command_that_led_to_a_pause_says_so() {
    let text = r#"{"ok":false,"error":"paused","paused":3,"pending":true}"#;
    let reply: Reply<()> = serde_json::from_str(text).unwrap();
    assert!(matches!(
        reply,
        Reply::Error {
            paused: Some(3),
            pending: true,
            ..
        }
    ));
    assert_eq!(to_wire(&reply), text);
}

#[test]
fn an_error_is_not_an_empty_success() {
    let reply: Reply<<request::Tree as Call>::Data> =
        serde_json::from_str(r#"{"ok":false,"error":"bad request"}"#).unwrap();
    assert!(matches!(reply, Reply::Error { .. }));
}

#[test]
fn argument_dependent_commands_end_read_batches_only_for_writes() {
    for (name, read, write) in [
        ("effects", "painted", "set"),
        ("effects", "node", "reset"),
        ("storage", "list", "remove"),
        ("trace", "peek", "start"),
        ("permissions", "list", "reset"),
        ("net_cache", "stats", "clear"),
    ] {
        let schedule = |op| {
            serde_json::from_value::<Request>(serde_json::json!({"cmd":name,"op":op}))
                .unwrap()
                .command
                .schedule()
        };
        assert_ne!(schedule(read), Schedule::Pump);
        assert_eq!(schedule(write), Schedule::Pump);
    }
}
