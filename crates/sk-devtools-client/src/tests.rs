use super::*;
use sk_devtools_proto::{network::Entry, reply::LogEntry};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

fn row(id: u32, tag: &str) -> Value {
    json!({"id":id,"kind":"element","tag":tag})
}
#[test]
fn diff_order_moves_reuse_and_recovery() {
    let mut m = Model::default();
    let mut root = row(1, "root");
    root["children"] = json!([row(2, "old"), row(3, "sibling")]);
    let base = json!({"event":"tree","seq":5,"root":root});
    m.ingest("tree", base.clone()).unwrap();
    let diff = json!({"event":"tree-diff","seq":6,"removed":[2],"added":[{"parent":1,"index":1,"node":row(2,"new")}],
        "moved":[{"parent":1,"index":0,"node":row(3,"sibling")}],"changed":[row(1,"updated")]});
    assert_eq!(
        m.ingest("tree-diff", diff.clone()).unwrap(),
        Update::Changed(vec![2])
    );
    let root = m.root.as_ref().unwrap();
    assert_eq!(root.tag, "updated");
    assert_eq!(root.children[1].as_ref().unwrap().tag, "new");
    assert_eq!(
        m.ingest("tree-diff", diff.clone()).unwrap(),
        Update::Refetch
    );
    m.ingest("tree", base.clone()).unwrap();
    let mut gap = diff;
    gap["seq"] = 8.into();
    assert_eq!(m.ingest("tree-diff", gap).unwrap(), Update::Refetch);
    assert!(m.root.is_none());
    m.ingest("tree", base).unwrap();
    assert_eq!(m.ingest("resync", Value::Null).unwrap(), Update::Refetch);
}

fn scripted(
    proto: u64,
    script: impl FnOnce(&mut BufReader<std::net::TcpStream>) + Send + 'static,
) -> (Client, Receiver<Event>, std::thread::JoinHandle<()>) {
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = server.local_addr().unwrap().port();
    let dir = std::env::temp_dir().join(format!("sk-client-{}-{port}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("devtools.json"),
        json!({"port":port,"token":"test"}).to_string(),
    )
    .unwrap();
    let (client, events) = Client::connect(dir.clone());
    let thread = std::thread::spawn(move || {
        let mut io = BufReader::new(server.accept().unwrap().0);
        io.get_ref()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        assert_eq!(read(&mut io)["cmd"], "ping");
        writeln!(
            io.get_mut(),
            "{}",
            json!({"ok":true,"data":{"proto":proto,"features":["sub"]}})
        )
        .unwrap();
        script(&mut io);
        std::fs::remove_file(dir.join("devtools.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    });
    assert!(
        matches!(events.recv_blocking(),Ok(Event::Connected(t)) if t.version==proto && t.features==["sub"])
    );
    (client, events, thread)
}
fn read(io: &mut BufReader<std::net::TcpStream>) -> Value {
    let mut line = String::new();
    io.read_line(&mut line).unwrap();
    let value: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["token"], "test");
    value
}
#[test]
fn interleaved_events_and_replies() {
    let (client, events, thread) = scripted(2, |io| {
        let first = read(io);
        let second = read(io);
        assert!(first["sub"].is_array());
        writeln!(io.get_mut(), "{}", json!({"event":"resync"})).unwrap();
        for req in [second, first] {
            writeln!(
                io.get_mut(),
                "{}",
                json!({"ok":true,"id":req["id"],"data":{}})
            )
            .unwrap()
        }
    });
    client.subscribe(4, 0, false);
    client.request(json!({"cmd":"styles"}));
    assert!(matches!(events.recv_blocking(), Ok(Event::Push(_))));
    assert!(
        matches!(events.recv_blocking(),Ok(Event::Reply{request,..}) if request["cmd"]=="styles")
    );
    thread.join().unwrap();
}
#[test]
fn snapshots_use_the_ordered_lane() {
    let (client, events, thread) = scripted(1, |io| {
        for cmd in ["windows", "logs", "tree", "net", "perf"] {
            let req = read(io);
            assert_eq!(req["cmd"], cmd);
            assert!(req.get("id").is_none());
            writeln!(io.get_mut(), "{}", json!({"ok":true,"data":null})).unwrap();
        }
    });
    client.snapshot(4, None);
    for _ in 0..5 {
        assert!(matches!(events.recv_blocking(), Ok(Event::Reply { .. })))
    }
    thread.join().unwrap();
}
#[test]
fn reconnect_reads_a_new_handshake() {
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = server.local_addr().unwrap().port();
    let dir = std::env::temp_dir().join(format!("sk-client-{}-{port}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (client, events) = Client::connect(dir.clone());
    assert!(matches!(
        events.recv_blocking(),
        Ok(Event::Offline {
            disabled: false,
            ..
        })
    ));
    std::fs::write(
        dir.join("devtools.json"),
        json!({"port":port,"token":"test"}).to_string(),
    )
    .unwrap();
    client.reconnect();
    let mut io = BufReader::new(server.accept().unwrap().0);
    assert_eq!(read(&mut io)["cmd"], "ping");
    writeln!(io.get_mut(), "{}", json!({"ok":true,"data":{"proto":2}})).unwrap();
    assert!(matches!(events.recv_blocking(), Ok(Event::Connected(t)) if t.version == 2));
    std::fs::remove_file(dir.join("devtools.json")).unwrap();
    std::fs::remove_dir(dir).unwrap();
    drop(io);
    assert!(matches!(
        events.recv_blocking(),
        Ok(Event::Offline { disabled: true, .. })
    ));
}

#[test]
fn an_app_that_starts_again_is_found_without_a_reconnect() {
    let dir = std::env::temp_dir().join(format!("sk-client-again-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (_client, events) = Client::connect(dir.clone());
    for pid in [7, 8] {
        assert!(matches!(events.recv_blocking(), Ok(Event::Offline { .. })));
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        std::fs::write(
            dir.join("devtools.json"),
            json!({"port":port,"token":"test"}).to_string(),
        )
        .unwrap();
        let mut io = BufReader::new(server.accept().unwrap().0);
        read(&mut io);
        let data = json!({"proto":2,"pid":pid,"features":["stack"]});
        writeln!(io.get_mut(), "{}", json!({"ok":true,"data":data})).unwrap();
        let Ok(Event::Connected(target)) = events.recv_blocking() else {
            panic!("not connected")
        };
        assert_eq!(target.pid, pid);
        assert!(target.has("stack"));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_handshake_written_before_the_wait_begins_ends_it() {
    let dir = std::env::temp_dir().join(format!("sk-client-early-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("devtools.json");
    std::fs::write(&file, "new").unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_tx, rx) = async_channel::unbounded();
    for tried in [None, Some(&b"old"[..])] {
        let found = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(10), wait(&file, tried, &rx)).await
        });
        assert_eq!(found, Ok(true));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_restart_empties_the_log_unless_it_is_preserved() {
    for preserve in [false, true] {
        let mut model = Model {
            preserve,
            ..Model::default()
        };
        let entries: Vec<_> = ["log", "reload", "log", "clear"]
            .iter()
            .enumerate()
            .map(|(seq, kind)| json!({"seq":seq,"at":0,"kind":kind,"text":""}))
            .collect();
        model.ingest("logs", json!({"entries":entries})).unwrap();
        assert_eq!(model.logs.len(), if preserve { 4 } else { 1 });
    }
}

#[test]
fn clearing_the_console_of_a_worker_leaves_the_others() {
    let mut model = Model::default();
    let line = |seq: u64, kind: &str, source: &str| json!({"seq":seq,"at":0,"kind":kind,"text":"x","source":source});
    let entries = json!([
        line(0, "log", "main"),
        line(1, "log", "worker:1"),
        line(2, "log", "isolate:2"),
        line(3, "clear", "worker:1"),
    ]);
    model.ingest("logs", json!({"entries":entries})).unwrap();
    let left: Vec<_> = model.logs.iter().map(|l| l.seq).collect();
    assert_eq!(left, [0, 2, 3]);
}

#[test]
fn a_journal_keeps_the_lines_of_earlier_runs() {
    let dir = std::env::temp_dir().join(format!("sk-journal-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = |text: &str| LogEntry {
        text: text.into(),
        ..LogEntry::default()
    };
    let texts = |entries: Vec<LogEntry>| entries.into_iter().map(|e| e.text).collect::<Vec<_>>();
    let app = |pid: u64, started: Option<u64>| Target {
        version: 2,
        features: vec![],
        pid,
        started,
        no_debugger: None,
    };
    assert!(Journal::open(&dir, &app(1, None)).is_none());
    std::fs::write(dir.join("manifest.json"), "{}").unwrap();

    let (mut journal, saved) = Journal::open(&dir, &app(1, None)).unwrap();
    assert!(saved.earlier.is_empty() && saved.run.is_empty());
    journal.append([&entry("a"), &entry("b")]);
    drop(journal);
    let saved = Journal::open(&dir, &app(1, None)).unwrap().1;
    assert!(saved.earlier.is_empty() && saved.run.is_empty());

    let (mut journal, _) = Journal::open(&dir, &app(1, Some(50))).unwrap();
    journal.append([&entry("c"), &entry("d")]);
    let (mut journal, saved) = Journal::open(&dir, &app(1, Some(50))).unwrap();
    assert_eq!(texts(saved.run), ["c", "d"]);
    journal.append([&entry("e")]);
    // The same process id, given out again.
    let (mut journal, saved) = Journal::open(&dir, &app(1, Some(60))).unwrap();
    assert_eq!((texts(saved.earlier).len(), saved.run.len()), (3, 0));
    for n in 0..5000 {
        journal.append([&entry(&n.to_string())]);
    }
    let kept = texts(Journal::open(&dir, &app(3, None)).unwrap().1.earlier);
    assert_eq!(kept.len(), MAX_LOGS);
    assert_eq!(kept.last().unwrap(), "4999");
    Journal::remove(&dir);
    let saved = Journal::open(&dir, &app(1, Some(60))).unwrap().1;
    assert!(saved.earlier.is_empty() && saved.run.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn subscriptions_bound_history_and_ignore_overlapping_snapshots() {
    let mut model = Model::default();
    for seq in 0..2010 {
        model
            .ingest(
                "logs",
                json!({"entries":[{"seq":seq,"at":0,"kind":"log","text":"test"}]}),
            )
            .unwrap();
    }
    assert_eq!(model.logs.front().unwrap().seq, 10);
    for received in 1..3 {
        let row = json!({"seq":1,"kind":"fetch","url":"https://example.test/","received":received});
        model.ingest("net", json!({"entries":[row]})).unwrap();
    }
    assert_eq!(model.requests.len(), 1);
    assert!(matches!(&model.requests[0], Entry::Row(row) if row.received == Some(2.)));
    for fps in 0..130 {
        model.ingest("perf", json!({"fps":fps})).unwrap();
    }
    assert_eq!(model.perf.front().unwrap()["fps"], 10);
}

#[test]
fn search_depth_round_trips_through_the_wire() {
    let mut node = row(100, "leaf");
    for id in (1..=MAX_DEPTH as u32).rev() {
        let mut parent = row(id, "div");
        parent["children"] = Value::Array(vec![node]);
        node = parent;
    }
    let line = json!({"event":"tree","seq":1,"root":node}).to_string();
    let mut model = Model::default();
    model
        .ingest("tree", serde_json::from_str(&line).unwrap())
        .unwrap();
    assert_eq!(find(model.root.as_ref().unwrap(), 100).unwrap().tag, "leaf");
}
