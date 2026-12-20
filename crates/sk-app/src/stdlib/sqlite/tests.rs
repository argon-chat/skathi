use super::*;
use fs::access::Grants;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn js(script: &'static str) {
    sk_runtime::testing::on_js_thread(move || {
        sk_runtime::JsRuntime::with(|rt| {
            crate::stdlib::install(rt);
            let result = rt
                .ctx()
                .eval(&format!(
                    r#"(()=>{{
                const {{Database,Statement,SQLiteError}}=__sk_std.sqlite, db=new Database();
                const fails=(f,T)=>{{try{{f()}}catch(e){{return e instanceof T}}return false}};
                try{{{script}}}finally{{db.close()}}
            }})()"#
                ))
                .unwrap();
            assert_eq!(result.as_bool(), Some(true), "{script}");
        });
    })
}
#[test]
fn cache_eviction_and_limit() {
    js(r#"
        const first=db.query("select 0"), second=db.query("select 1");
        for(let i=2;i<20;i++)db.query("select "+i);
        if(first!==db.query("select 0"))return false;
        db.query("select 20");
        if(second===db.query("select 1")||second.get()["1"]!==1)return false;
        const max="select 1".padEnd(65536), big=max+" ";
        return db.query(max)===db.query(max)&&db.query(big)!==db.query(big);
    "#)
}
#[test]
fn bindings_and_types() {
    js(r#"
        for(const text of ["","word","caf\u00e9","\u03bb\0\ud83d\udc1d"]){
            if(db.query("select ? as s").get(text).s!==text)return false;
        }
        const s=db.prepare("select $a as a,:b as b,@c as c");
        if(s.values({a:1,":b":2,c:true,extra:4})[0].join()!=="1,2,1")return false;
        return [()=>s.get({a:1}),()=>s.get(1),... [new Date(),new Map(),new Set(),Promise.resolve()].map(v=>()=>db.query("select ?").get(v))]
            .every(f=>fails(f,TypeError)) && fails(()=>db.query("select ?").get(2n**63n),RangeError);
    "#)
}
#[test]
fn copied_blob_survives_transfer() {
    js(r#"
        const data=new Uint8Array(4096).fill(0xa5);
        db.function("detach",()=>{new Uint8Array(data.buffer.transfer()).fill(0);__sk_std.gc.collect();return 1});
        const row=db.prepare("select detach(),? as b").get(data);
        return data.byteLength===0&&row.b.length===4096&&row.b.every(n=>n===0xa5);
    "#)
}
#[test]
fn shapes_and_lifetime() {
    js(r#"
        const s=new Database().prepare("select 1 as a,2 as a union all select 3,4");
        __sk_std.gc.collect();
        class Row{constructor(){throw Error()}}
        const rows=s.as(Row).all();
        const indexed=db.query('select 4 as "0",5 as "__proto__"').get();
        return rows.every(r=>r instanceof Row)&&rows[0].a===2&&rows[1].a===4&&indexed[0]===4&&indexed.__proto__===5;
    "#)
}
#[test]
fn callbacks_busy_and_gc() {
    js(r#"
        let busy=0;
        db.function("f",()=>{busy+=fails(()=>db.close(),TypeError);return 1});
        db.onInsert=()=>{busy+=fails(()=>db.run("select 1"),TypeError)};
        db.run("create table a(n);insert into a values(f()),(f())");
        db.aggregate("total_js",{start:()=>[],step(a,n){a.push(n);__sk_std.gc.collect()},result:a=>a.length});
        if(db.query("select total_js(n) as n from a").get().n!==2||busy!==4)return false;
        const sentinel={};db.function("bad",()=>{throw sentinel});
        try{db.run("select bad()")}catch(e){return e===sentinel}
        return false;
    "#)
}
#[test]
fn finalizers_never_call_into_js() {
    js(r#"
        db.run("create table t(x);insert into t values(1),(2),(3)");
        let collecting=false, reached=false;
        db.aggregate("jsw",{start:0,step:(a,x)=>a+x,inverse:(a,x)=>a-x,result:a=>{if(collecting)reached=true;return a}});
        const abandon=()=>{for(let i=0;i<50;i++)db.prepare("select jsw(x) over (order by x) from t").iterate().next()};
        abandon();
        db.function("churn",()=>{
            collecting=true;
            for(let i=0;i<20;i++){__sk_std.gc.collect();for(let j=0;j<2000;j++)new Array(64)}
            collecting=false;
            return 1;
        });
        db.query("select churn()").get();
        db.query("select churn()").get();
        return !reached&&db.query("select 1 as one").get().one===1;
    "#)
}
#[test]
fn stale_callback_error_is_dropped() {
    js(r#"
        let late=false;
        db.aggregate("w",{start:0,step:(a,x)=>a+x,inverse:(a,x)=>a-x,result:a=>{if(late)throw new Error("late");return a}});
        const it=db.prepare("select w(x) over (order by x) from (select 1 x union all select 2)").iterate();
        it.next();late=true;it.return();late=false;
        return db.query("select 1 as one").get().one===1;
    "#)
}
#[test]
fn errors_hooks_and_schema_changes() {
    js(r#"
        const seen=[];
        db.onUpdate=(d,t,id,s)=>seen.push([t,id,s]);
        db.onDelete=db.onUpdate;
        db.exec("create table a(n unique);insert into a values(1);update a set n=2;delete from a where n=2");
        if(seen.length!==2||seen.some(([t,id,s])=>t!=="a"||id!==1||s!=="main"))return false;
        const s=db.query("select * from a");
        db.run("insert into a values(1)");
        if(s.get().n!==1)return false;
        db.exec("alter table a add column b default 'ok'");
        if(s.get().b!=="ok")return false;
        try{db.run("insert into a(n) values(1)");return false}
        catch(e){
            if(!(e instanceof SQLiteError && e instanceof Error) || e.code!=="SQLITE_CONSTRAINT_UNIQUE" ||
               e.baseCode!=="SQLITE_CONSTRAINT" || e.errno!==2067)return false;
        }
        try{db.loadExtension("x")}catch(e){return e.name==="NotSupportedError"}
        return false;
    "#)
}
#[test]
fn aggregate_failure_preserves_exception_and_releases_groups() {
    js(r#"
        const error={};
        db.aggregate("total_js",{start:0,step(a,n){if(n<0)throw error;return a+n}});
        try{db.run("select total_js(-1)");return false}catch(e){if(e!==error)return false}
        const q=db.query("select total_js(n) as n from (select 1 n union all select 2) group by n order by n");
        return q.all().map(row=>row.n).join()==="1,2"&&q.get().n===1;
    "#)
}
#[test]
fn transaction_unwind_and_cursor_reset() {
    js(r#"
        db.run("create table a(n)");
        let inner;
        const tx=db.transaction(()=>{inner=db.begin();db.run("insert into a values(1)");return Promise.resolve()});
        if(!fails(tx,TypeError)||inner.active||db.inTransaction||db.query("select * from a").get()!==null)return false;
        const s=db.query("select 1 as n union all select 2"), it=s.iterate();
        if(it.next().value.n!==1||s.get().n!==1||!fails(()=>it.next(),TypeError))return false;
        const t=db.begin(),u=db.begin();
        if(!fails(()=>t.commit(),TypeError))return false;
        u.rollback();t.commit();
        return !t.active&&!u.active;
    "#)
}
#[test]
fn close_and_integers() {
    js(r#"
        db.run("create table a(id integer primary key)");
        const r=db.run("insert into a values(?)",9007199254740993n);
        const s=db.query("select id from a");
        if(r.lastInsertRowid!==9007199254740993n||!fails(()=>s.get(),RangeError)||s.safeIntegers(true).get().id!==r.lastInsertRowid)return false;
        db.run("begin;insert into a values(1)");
        db.close(true);s.finalize();
        return s.isFinalized&&s.toString()===""&&fails(()=>s.get(),TypeError);
    "#)
}
#[test]
fn forget_one_context() {
    sk_runtime::testing::on_js_thread(|| {
        sk_runtime::JsRuntime::with(|rt| {
            crate::stdlib::install(rt);
            let c = rt.ctx();
            c.eval("globalThis.sqlTemp=new __sk_std.sqlite.Database();sqlTemp.run('begin')")
                .unwrap();
            forget(ContextId(u64::MAX));
            assert_eq!(
                c.eval("sqlTemp.inTransaction").unwrap().as_bool(),
                Some(true)
            );
            database::forget_context(rt.raw(), c.id());
            assert_eq!(
                c.eval(
                    "(()=>{try{sqlTemp.run('select 1')}catch(e){return e instanceof TypeError}})()"
                )
                .unwrap()
                .as_bool(),
                Some(true)
            );
        })
    })
}
#[test]
fn paths_and_uris() {
    let base = std::env::temp_dir();
    let mut opt = sql::OpenOptions::default();
    let path = scope::resolve("file:sub/../x?mode=ro&immutable=1", Some(&base), &mut opt).unwrap();
    assert_eq!(Path::new(&path), base.join("x"));
    assert!(opt.readonly && opt.immutable && !opt.create);
    let absolute = base.join("a b%.db");
    let uri = absolute
        .to_str()
        .unwrap()
        .replace('\\', "/")
        .replace('%', "%25")
        .replace(' ', "%20");
    let uri = if uri.starts_with('/') {
        uri
    } else {
        format!("/{uri}")
    };
    for name in [format!("file://{uri}"), format!("file://localhost{uri}")] {
        let mut opt = sql::OpenOptions::default();
        let path = scope::resolve(&name, None, &mut opt).unwrap();
        assert_eq!(Path::new(&path), absolute);
    }
    let mut opt = sql::OpenOptions::default();
    let path = scope::resolve("file:x?mode%3Dro", Some(&base), &mut opt).unwrap();
    assert_eq!(Path::new(&path), base.join("x"));
    assert!(opt.readonly);
    for name in [
        "file:x?vfs=unix",
        "file:x?cache=shared",
        "file:x?mode=no",
        "file:x?immutable=0",
        "file://server/x",
        "file:x%zz",
        "file:x%+1",
    ] {
        assert!(scope::resolve(name, Some(&base), &mut opt).is_err())
    }
    assert!(scope::resolve("x", None, &mut opt).is_err());
    assert_eq!(
        scope::resolve("file:x?mode=memory", None, &mut opt).unwrap(),
        ":memory:"
    );
}
#[test]
fn memory_limit() {
    let mut conn = Connection::open(
        &sql::Scope::isolated(|_, _, _| Ok(())),
        "",
        &Default::default(),
    )
    .unwrap();
    let budget = guard::bound(&mut conn, 1 << 20, true).unwrap();
    conn.progress_handler(Some(budget), || false);
    for sql in [
        "pragma max_page_count=1000000",
        "pragma cache_size=-1000000",
        "pragma mmap_size=1000000000",
    ] {
        assert!(conn.exec(sql).is_err(), "{sql}");
    }
    conn.exec("pragma cache_size").unwrap();
    conn.exec("create table a(x)").unwrap();
    assert_eq!(
        conn.exec("insert into a values(zeroblob(196608)),(zeroblob(196608)),(zeroblob(196608))")
            .unwrap_err()
            .primary,
        13
    );
    conn.exec("create temp table t(x)").unwrap();
    assert_eq!(
        conn.exec(
            "with recursive c(n) as (select 1 union all select n+1 from c where n<4000)
             insert into t select zeroblob(1000) from c"
        )
        .unwrap_err()
        .primary,
        9
    );
}
fn writable(root: &Path) -> Grants {
    Grants {
        own: vec![],
        host: vec![],
        read: vec![],
        write: vec![root.to_owned()],
        picked: vec![],
        embedded: false,
        isolate: None,
    }
}
fn copy(root: &Path, source: &str, key: Option<[u8; 32]>, budget: Option<u64>) -> pool::Copy {
    pool::Copy {
        scope: scope::scope(writable(root)),
        source: root.join(source).to_str().unwrap().into(),
        options: sql::OpenOptions {
            readonly: true,
            create: false,
            ..Default::default()
        },
        image: None,
        destination: root.join(format!("{source}-copy")).to_str().unwrap().into(),
        target: sql::OpenOptions {
            key,
            ..Default::default()
        },
        pages: 0,
        budget,
    }
}
#[test]
fn backups_keep_page_size_and_stop() {
    let root = std::env::temp_dir().join(format!("sk-sqlite-copy-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let root = crate::permissions::canonical(&root).unwrap();
    let scope = scope::scope(writable(&root));
    let plain = sql::OpenOptions {
        wal: false,
        ..Default::default()
    };
    let name = |n: &str| root.join(n).to_str().unwrap().to_owned();
    Connection::open(&scope, &name("big"), &plain)
        .unwrap()
        .exec("pragma page_size=8192;create table a(b);insert into a values(zeroblob(4000000))")
        .unwrap();
    let steps = Cell::new(0);
    copy(&root, "big", None, None)
        .run(
            || false,
            |_, _, report| steps.set(steps.get() + usize::from(report)),
        )
        .unwrap();
    assert_eq!(steps.get(), 1);
    let mut image = copy(&root, "big", None, None);
    image.image = Some(std::fs::read(root.join("big")).unwrap());
    image.source = String::new();
    image.destination = name("image-copy");
    image.pages = 1;
    image.run(|| false, |_, _, _| {}).unwrap();
    for copied in ["big-copy", "image-copy"] {
        let db = Rc::new(Connection::open(&scope, &name(copied), &Default::default()).unwrap());
        for (sql, value) in [
            ("pragma page_size", Value::Integer(8192)),
            ("pragma journal_mode", Value::Text("wal".into())),
            ("select length(b) from a", Value::Integer(4000000)),
        ] {
            let s = db.prepare(sql).unwrap();
            assert!(s.step().unwrap());
            assert_eq!(s.column(0), value, "{copied}: {sql}");
        }
    }
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    let mut stopped = copy(&root, "big", None, None);
    stopped.destination = name("stopped");
    let error = stopped
        .run(
            move || counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 0,
            |_, _, _| {},
        )
        .unwrap_err();
    assert_eq!(error.primary, 4);
    assert_eq!(
        copy(&root, "big", Some([1; 32]), Some(1 << 20))
            .run(|| false, |_, _, _| {})
            .unwrap_err()
            .primary,
        7
    );
    std::fs::remove_dir_all(root).unwrap();
}
struct Owner;
impl crate::permissions::Owner for Owner {
    fn alive(&self) -> bool {
        true
    }
    fn reserve(&self, _: usize) -> bool {
        true
    }
    fn release(&self, _: usize) {}
}
#[test]
fn path_policy_and_rollback() {
    let root = std::env::temp_dir().join(format!("sk-sqlite-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let root = crate::permissions::canonical(&root).unwrap();
    let hidden = root.join("host");
    std::fs::create_dir_all(&hidden).unwrap();
    let file = root.join("file");
    let file = file.to_str().unwrap();
    let mut grants = Grants {
        own: vec![],
        host: vec![hidden.clone()],
        read: vec![],
        write: vec![root.clone()],
        picked: vec![],
        embedded: false,
        isolate: None,
    };
    let scope = scope::scope(grants.clone());
    let open = |p: &Path| Connection::open(&scope, p.to_str().unwrap(), &Default::default());
    for path in [hidden.join("x"), root.parent().unwrap().join("outside")] {
        assert_eq!(open(&path).err().unwrap().primary, 3)
    }
    let db = open(Path::new(file)).unwrap();
    db.exec("create table a(x);begin;insert into a values(1)")
        .unwrap();
    db.close().unwrap();
    #[cfg(windows)]
    let other = PathBuf::from(file.to_uppercase());
    #[cfg(unix)]
    let other = {
        let link = root
            .parent()
            .unwrap()
            .join(format!("sk-sqlite-link-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&root, &link).unwrap();
        link.join("file")
    };
    let db = Connection::open(&scope, other.to_str().unwrap(), &Default::default()).unwrap();
    db.exec("insert into a values(2);delete from a where x=2")
        .unwrap();
    db.close().unwrap();
    #[cfg(unix)]
    std::fs::remove_file(other.parent().unwrap()).unwrap();
    let db = Rc::new(open(Path::new(file)).unwrap());
    let s = db.prepare("select count(*) from a").unwrap();
    assert!(s.step().unwrap());
    assert_eq!(s.column(0), Value::Integer(0));
    drop(s);
    let writer = db;
    grants.read = grants.write.clone();
    grants.write.clear();
    let ro = scope::scope(grants.clone());
    let db = Connection::open(&ro, "", &Default::default()).unwrap();
    db.exec(&format!("attach '{}' as ro", file.replace('\'', "''")))
        .unwrap();
    assert_eq!(
        db.exec("insert into ro.a values(1)").unwrap_err().primary,
        8
    );
    drop(db);
    writer.exec("pragma journal_mode=delete").unwrap();
    drop(writer);
    let db = Connection::open(&ro, "", &Default::default()).unwrap();
    db.exec(&format!("attach '{}' as ro", file.replace('\'', "''")))
        .unwrap();
    assert_eq!(
        db.exec("insert into ro.a values(1)").unwrap_err().primary,
        8
    );
    drop(db);
    grants.isolate = Some(crate::permissions::Scope::new(
        Default::default(),
        vec![],
        vec![],
        Arc::new(Owner),
    ));
    assert_eq!(
        Connection::open(&scope::scope(grants), file, &Default::default())
            .err()
            .unwrap()
            .primary,
        3
    );
    std::fs::remove_dir_all(root).unwrap();
}

fn async_js(script: &'static str) {
    async_js_with_limit(script, None)
}
fn async_js_with_limit(script: &'static str, memory: Option<u64>) {
    use sk_runtime::runtime::{PUMP_MICROTASKS, PUMP_TIMERS};
    sk_runtime::testing::on_js_thread(move || {
        sk_runtime::JsRuntime::with(|rt| {
            crate::stdlib::install(rt);
            let c = rt.ctx();
            guard::limits(rt.raw(), memory, None);
            c.eval(&format!(r#"
                globalThis.answer=null;
                (async()=>{{
                    const {{SQL,SQLiteError}}=__sk_std.sqlite;
                    const sql=new SQL(undefined,{{busyTimeout:10}});
                    const slow=()=>sql`with recursive seq(n) as (values(0) union all select n+1 from seq) select sum(n) from seq`;
                    const code=p=>p.then(()=>null,e=>e instanceof SQLiteError?e.code:e.name);
                    try{{{script}}}finally{{await sql.close({{timeout:0}})}}
                }})().then(v=>answer=String(v),e=>answer=String(e)+" "+e.stack);0
            "#)).unwrap();
            let end = Instant::now() + Duration::from_secs(15);
            loop {
                rt.pump(PUMP_MICROTASKS | PUMP_TIMERS);
                if let Ok(value) = c.eval("answer").and_then(|v| c.read_string(v)) {
                    assert_eq!(value, "true", "{script}");
                    break;
                }
                assert!(Instant::now() < end, "did not settle: {script}");
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    })
}
#[test]
fn lazy_fifo_and_bound_copies() {
    async_js(
        r#"
        const blob=new Uint8Array([7]);
        const insert=sql`insert into t values(${blob})`;
        blob.fill(9);
        if(!(sql instanceof SQL && sql instanceof Function && insert instanceof Promise) ||
            insert.constructor===Promise || typeof sql.aggregate!=="undefined")return false;
        await sql`create table t(x)`;
        const [a,b,c]=await Promise.all([insert,sql`insert into t values(3)`,sql`select * from t`.values()]);
        const d=await sql`select 1 as x,2 as x`.finally(()=>{});
        return a.lastInsertRowid===1 && b.affectedRows===1 && c.count===2 && c[0][0][0]===7 && c[1][0]===3 && d[0].x===2;
    "#,
    )
}
#[test]
fn fragments_are_branded() {
    async_js(
        r#"
        const table=sql('a"b');
        await sql`create table ${table}(x,y)`;
        await sql`insert into ${table} ${sql([{x:1,y:"a"},{x:2,y:"b"}])}`;
        await sql`update ${table} set ${sql({y:"c"})} where x=1`;
        for(const v of [{sql:"delete from t"},Object.create(table)]){
            try{await sql`select ${v}`;return false}catch(e){if(!(e instanceof TypeError))return false}
        }
        const rows=await sql`select y from ${table} where x in ${sql([1,2])} order by x`;
        return rows.map(r=>r.y).join()==="c,b"
    "#,
    )
}
#[test]
fn pinned_transactions() {
    async_js(
        r#"
        await sql`create table t(x)`;
        let stale;
        const busy=await sql.begin("immediate",async tx=>{
            stale=tx;
            await tx`insert into t values(1)`;
            try{await tx.savepoint(async sp=>{
                await sp`insert into t values(2)`;
                throw 123
            })}catch(e){if(e!==123)throw e}
            await tx.savepoint(sp=>sp`insert into t values(3)`);
            return code(sql`select 1`)
        });
        try{await sql.begin(async tx=>{await tx`delete from t`;throw 456})}catch(e){if(e!==456)throw e}
        return busy==="SQLITE_BUSY" && await code(stale`select 1`)==="TypeError" &&
            (await sql`select x from t`.values()).join()==="1,3"
    "#,
    )
}
#[test]
fn cancel_does_not_follow_the_next_query() {
    async_js(
        r#"
        const first=slow().execute(),second=sql`select 42 n`.execute(),third=slow().execute();
        const results=Promise.all([code(first),second,code(third)]);
        third.cancel();first.cancel();first.cancel();
        const [a,b,c]=await results;
        return a==="SQLITE_INTERRUPT" && b[0].n===42 && c===a;
    "#,
    )
}
#[test]
fn close_drains_and_interrupts() {
    async_js(
        r#"
        const drain=new SQL();
        const q=drain`select 42 n`.execute();
        await drain.close();
        const running=code(slow()),queued=code(sql`select 1`);
        await sql.close({timeout:0.01});
        return (await q)[0].n===42 && await running==="SQLITE_INTERRUPT" && await queued==="SQLITE_INTERRUPT";
    "#,
    )
}
#[test]
fn cursor_return_and_collection() {
    async_js(
        r#"
        const start=()=>sql`select 1 n union all select 2`.cursor(1);
        const c=start();
        if((await c.next()).value[0].n!==1)return false;
        const wait=sql`select 3 n`.execute();
        await c.return();
        if((await wait)[0].n!==3 || !(await c.next()).done)return false;
        const patient=new SQL(undefined,{busyTimeout:10000});
        await (async()=>{const abandoned=patient`select 1 n union all select 2`.cursor(1);await abandoned.next()})();
        let settled=false;
        const more=patient`select 4 n`.execute().finally(()=>{settled=true});
        for(let i=0;i<200&&!settled;i++){
            await new Promise(resolve=>setTimeout(resolve,10));
            __sk_std.gc.collect();
        }
        const n=(await more)[0].n;
        await patient.close();
        return n===4
    "#,
    )
}
#[test]
fn innocuous_schema_functions() {
    js(r#"
        db.run("create table a(n);insert into a values(1)");
        db.function("twice",{deterministic:true},x=>2*x);
        if(!fails(()=>db.run("create index ix on a(twice(n))"), SQLiteError))return false;
        db.function("twice",{deterministic:true,innocuous:true},x=>2*x);
        db.run("create index ix on a(twice(n))");
        db.aggregate("total_js",{innocuous:true,start:0,step:(a,x)=>a+x});
        db.run("create view v as select total_js(twice(n)) n from a");
        return db.query("select * from v").get().n===2 && db.query("pragma trusted_schema").get().trusted_schema===0
    "#)
}

#[test]
fn context_end_drops_queued_work() {
    sk_runtime::testing::on_js_thread(|| {
        sk_runtime::JsRuntime::with(|rt| {
            crate::stdlib::install(rt);
            let config = database::config(rt.raw(), "", UNDEF, 5000).ok().unwrap();
            let strand = pool::Strand::new(rt.raw(), config);
            let (send, recv) = std::sync::mpsc::channel();
            let begin = send.clone();
            strand.submit(1, 0, pool::Op::Begin("immediate"), move |out| {
                begin.send(out.is_ok()).unwrap()
            });
            let deadline = Instant::now() + Duration::from_secs(10);
            let pump = || loop {
                tasks::pump(rt.raw());
                if let Ok(v) = recv.try_recv() {
                    break v;
                }
                assert!(Instant::now() < deadline);
                std::thread::yield_now()
            };
            assert!(pump());
            let run = |id, frame, text: &str| {
                let reply = send.clone();
                strand.submit(
                    id,
                    frame,
                    pool::Op::Run(
                        pool::Statement {
                            text: text.into(),
                            script: false,
                            bindings: vec![],
                        },
                        None,
                    ),
                    move |_| reply.send(false).unwrap(),
                );
            };
            run(2,1,"with recursive c(n) as (values(0) union all select n+1 from c) select sum(n) from c");
            run(3, 0, "select 1");
            pool::forget(rt.ctx().id());
            strand.close(None, Some(Box::new(move || send.send(true).unwrap())));
            assert!(pump());
        })
    })
}
#[test]
fn cancelled_cursor_releases_its_connection() {
    async_js(
        r#"
        const q=sql`select 1 n union all select 2`;
        const cursor=q.cursor(1);
        await cursor.next();
        const after=sql`select 3 n`.execute();
        q.cancel();
        return await code(cursor.next())==="SQLITE_INTERRUPT" && (await after)[0].n===3;
    "#,
    )
}

#[test]
fn close_interrupts_pending_transaction_callback() {
    async_js(
        r#"
        let signal, resume;
        const started=new Promise(resolve=>signal=resolve);
        const pending=code(sql.begin(()=>new Promise(resolve=>{resume=resolve;signal()})));
        await started;
        await sql.close({timeout:0});
        const result=await pending;
        resume();
        await Promise.resolve();
        return result==="SQLITE_INTERRUPT"
    "#,
    )
}

#[test]
fn cursor_blocks_other_queries_for_busy_timeout() {
    async_js(
        r#"
        const c=sql`select 1 union all select 2`.cursor(1);
        await c.next();
        const blocked=await code(sql`select 3`);
        const begin=await code(sql.begin(()=>4));
        await c.return();
        const nested=await sql.begin(async tx=>{
            const cursor=tx`select 1 union all select 2`.cursor(1);
            await cursor.next();
            const query=await code(tx`select 3`);
            const sp=await code(tx.savepoint(()=>4));
            await cursor.return();
            return [query,sp];
        });
        return [blocked,begin,...nested].every(v=>v==="SQLITE_BUSY") && (await sql`select 5 n`)[0].n===5;
    "#,
    )
}

#[test]
fn close_without_timeout_in_callback_rejects() {
    async_js(
        r#"
        return await sql.begin(async tx=>{
            if(await code(sql.close())!=="TypeError")return false;
            const result=await tx.savepoint(async()=>code(sql.close({})));
            return result==="TypeError" && (await tx`select 1 n`)[0].n===1;
        })
    "#,
    )
}

#[test]
fn unsafe_runs_script_and_refuses_a_bound_tail() {
    async_js(
        r#"
        const out=await sql.unsafe("create table t(x); insert into t values('a;b'); select x from t;");
        if(out[0].x!=="a;b" || out.command!=="SELECT")return false;
        const invalid=await code(sql.unsafe("insert into t values(?); delete from t",[3]));
        if(invalid!=="TypeError" || (await sql`select * from t`).length!==1)return false;
        const result=await sql.unsafe("select ? x; -- ignored ;\n /* ; */ ;",[4]);
        await sql.unsafe("create trigger duplicate after insert on t begin insert into t values('x'); end; insert into t values(5)",[]);
        return result[0].x===4 && (await sql`select * from t`).length===3;
    "#,
    )
}

#[test]
fn isolate_rows_have_a_quarter_of_the_budget() {
    async_js_with_limit(
        r#"
        const large=()=>sql`select zeroblob(600000) b union all select zeroblob(600000)`;
        if(await code(large())!=="SQLITE_NOMEM")return false;
        let n=0;
        for await(const batch of large().cursor(1)){n+=batch[0].b.length}
        return n===1200000
    "#,
        Some(4 * 1024 * 1024),
    )
}

fn script(text: &str) -> pool::Op {
    pool::Op::Run(
        pool::Statement {
            text: text.into(),
            bindings: vec![],
            script: true,
        },
        None,
    )
}

#[test]
fn lock_retries_yield_to_commit_and_can_be_cancelled() {
    use pool::{Op, Strand};
    use sk_runtime::runtime::{PUMP_MICROTASKS, PUMP_TIMERS};
    use std::sync::mpsc::{channel, Receiver};
    sk_runtime::testing::on_js_thread(|| {
        sk_runtime::JsRuntime::with(|rt| {
            crate::stdlib::install(rt);
            let dir = tempfile::tempdir().unwrap();
            let root = crate::permissions::canonical(dir.path()).unwrap();
            let path = root.join("locks.db").to_str().unwrap().to_string();
            let scope = scope::scope(writable(&root));
            let new = || {
                Strand::new(
                    rt.raw(),
                    database::Config {
                        scope: scope.clone(),
                        path: path.clone(),
                        options: sql::OpenOptions {
                            busy_timeout: 60000,
                            ..Default::default()
                        },
                        safe: false,
                        strict: true,
                    },
                )
            };
            let send = |s: &Arc<Strand>, id, frame, op| {
                let (tx, rx) = channel();
                s.submit(id, frame, op, move |r| {
                    let _ = tx.send(r);
                });
                rx
            };
            let end = Instant::now() + Duration::from_secs(15);
            let receive = |rx: Receiver<Result<pool::Batch, pool::Failure>>| loop {
                rt.pump(PUMP_MICROTASKS | PUMP_TIMERS);
                if let Ok(v) = rx.try_recv() {
                    break v;
                }
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(1));
            };
            let wait = |s: &Arc<Strand>| {
                while !s.waiting_on_lock() {
                    assert!(Instant::now() < end);
                    std::thread::yield_now()
                }
            };
            let writer = new();
            receive(send(
                &writer,
                1,
                0,
                script("pragma journal_mode=delete; create table t(x)"),
            ))
            .unwrap();
            receive(send(&writer, 2, 0, Op::Begin("immediate"))).unwrap();
            let blocked = new();
            let query = send(&blocked, 1, 0, script("insert into t values(1)"));
            wait(&blocked);
            blocked.cancel(1);
            assert!(matches!(receive(query),Err(pool::Failure::Sql(e)) if e.primary==9));

            let script_wait = send(
                &blocked,
                2,
                0,
                script(
                    "create temp table a(x); insert into a values(42);
                 insert into t select * from a; select * from t",
                ),
            );
            let contenders: Vec<_> = (0..6)
                .map(|_| {
                    let s = new();
                    let begin = send(&s, 1, 0, Op::Begin("immediate"));
                    (s, begin)
                })
                .collect();
            // Pause the owner pump until every contender has yielded its worker.
            wait(&blocked);
            for (s, _) in &contenders {
                wait(s)
            }
            let commit = send(&writer, 3, 2, Op::End(true));
            receive(commit).unwrap();
            let mut connections = vec![writer, blocked];
            let mut pending = contenders;
            while !pending.is_empty() {
                rt.pump(PUMP_MICROTASKS | PUMP_TIMERS);
                assert!(Instant::now() < end);
                if let Some(i) = pending
                    .iter()
                    .position(|(_, rx)| rx.try_recv().map(|r| r.unwrap()).is_ok())
                {
                    let (s, _) = pending.swap_remove(i);
                    receive(send(&s, 2, 1, Op::End(true))).unwrap();
                    connections.push(s);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(receive(script_wait).unwrap().values, [Value::Integer(42)]);
            let writer = &connections[0];
            let reader = Connection::open(&scope, &path, &Default::default()).unwrap();
            reader.exec("begin;select * from t").unwrap();
            receive(send(writer, 4, 0, Op::Begin("immediate"))).unwrap();
            receive(send(writer, 5, 4, script("insert into t values(99)"))).unwrap();
            let pending_commit = send(writer, 6, 4, Op::End(true));
            wait(writer);
            reader.exec("commit").unwrap();
            receive(pending_commit).unwrap();
            assert_eq!(
                receive(send(writer, 7, 0, script("select count(*) from t")))
                    .unwrap()
                    .values,
                [Value::Integer(2)]
            );
            drop(reader);
            for s in connections {
                let (tx, rx) = channel();
                s.close(
                    None,
                    Some(Box::new(move || {
                        tx.send(Ok(pool::Batch::default())).unwrap()
                    })),
                );
                receive(rx).unwrap();
            }
        })
    })
}
