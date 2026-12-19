import { expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { join } from "node:path";
import { launch, needs, WORK_DIR, type SkApp } from "../src/index";

const it = (await needs("sqlite")) ? test : test.skip;
async function evaluate(app: SkApp, body: string): Promise<unknown> {
  await app.eval(`globalThis.sqlResult=null;
    (async()=>{${body}})().then(value=>globalThis.sqlResult=JSON.stringify({value}), e=>globalThis.sqlResult=JSON.stringify({error:String(e),stack:e.stack}));1`);
  for (const end = Date.now() + 30000; Date.now() < end; await Bun.sleep(20)) {
    const raw = await app.eval("globalThis.sqlResult");
    if (typeof raw === "string") {
      const result = JSON.parse(raw) as { value?: unknown; error?: string; stack?: string };
      if (result.error) throw new Error(result.error + "\n" + result.stack);
      return result.value;
    }
  }
  throw new Error("SQLite operation did not settle");
}

it("opens files, copies rows, scopes transactions and releases writer locks", async () => {
  mkdirSync(WORK_DIR, { recursive: true });
  const root = mkdtempSync(join(WORK_DIR, "sqlite-"));
  mkdirSync(join(root, "granted"));
  const start = async () =>
    launch({
      app: "packages/test/fixtures/sqlite/src/main.ts",
      label: "sqlite",
      env: { SK_DATA_DIR: join(root, "host/profile"), HOME: root, USERPROFILE: root },
    });
  let app: SkApp | undefined;
  try {
    app = await start();
    expect(
      await evaluate(
        app,
        `
      const db=new Database("items.db");
      db.run("create table a(n integer primary key,b blob)");
      db.prepare("insert into a values($n,$b)").run({n:1,b:new Uint8Array([5,6])});
      db.run("insert into a values(?,?)",2,new Uint8Array(0));
      class Item{constructor(){throw Error()}}
      const s=db.query("select * from a order by n").as(Item);
      let cloneError;
      try{structuredClone(db)}catch(e){cloneError=e.name}
      const out=[cloneError,db.query("pragma journal_mode").get().journal_mode,s instanceof Statement,s.get() instanceof Item,
        s.all().length,s.values()[0][1][1],[...s.iterate()].map(x=>x.n),s.columnNames,s.declaredTypes,s.columnTypes,disposable()];
      db.close(true);return out;
    `,
      ),
    ).toEqual([
      "DataCloneError",
      "wal",
      true,
      true,
      2,
      6,
      [1, 2],
      ["n", "b"],
      ["INTEGER", "BLOB"],
      ["INTEGER", "BLOB"],
      42,
    ]);
    await app.close();
    app = await start();
    expect(
      await evaluate(
        app,
        `
      const db=new Database("items.db",{create:false});
      const n=db.query("select count(*) n from a").get().n;
      db.run("create table t(x)");
      db.transaction(()=>{db.run("insert into t values(1)");try{db.transaction(()=>{db.run("insert into t values(2)");throw 0})()}catch{}}).immediate();
      disposeScope(db);
      let threw=false;
      try{db.transaction(()=>{db.run("insert into t values(3)");return Promise.resolve()})()}catch(e){threw=e instanceof TypeError}
      const tx=db.begin();db.run("insert into t values(4)");tx.commit();
      const out=[n,threw,db.query("select x from t").values()];db.close();return out;
    `,
      ),
    ).toEqual([2, true, [[1], [4]]]);
    expect(
      await evaluate(
        app,
        `
      const db=new Database();
      const seen=[];db.onInsert=function(d,t,id,s){seen.push([d===this,t,id,s])};
      db.function("twice",{deterministic:true},x=>2*x);
      db.run("pragma trusted_schema=on;create table t(x);create index ix on t(twice(x));insert into t values(1),(2),(3)");
      const opts={start:0,step:(a,x)=>a+x};
      db.aggregate("total_js",opts);
      db.aggregate("rolling",{...opts,inverse:(a,x)=>a-x});
      const s=db.query("select 9007199254740993 n");
      let range=false;try{s.get()}catch(e){range=e instanceof RangeError}
      const out=[seen[0],db.query("select total_js(x) n from t").get().n,db.query("select rolling(x) over(order by x rows 1 preceding) from t").values(),range,String(s.safeIntegers(true).get().n)];
      db.close();return out;
    `,
      ),
    ).toEqual([[true, "t", 1, "main"], 6, [[1], [3], [5]], true, "9007199254740993"]);
    expect(
      await evaluate(
        app,
        `
      const db=new Database("items.db");
      const copy=Database.deserialize(db.serialize());
      let progress=false;
      await copy.backup("backup.db",{pagesPerStep:1,onProgress:(left,n)=>{if(left===0&&n>0)progress=true}});
      const backup=new Database("backup.db",{readonly:true});
      const n=backup.query("select count(*) n from a").get().n;
      backup.close();copy.close();db.close();
      const key=new Uint8Array(32).fill(7);
      const keyed=globalThis.keyed=new Database("keyed.db",{key});
      keyed.run("create table t(x);insert into t values('encrypted-marker');pragma wal_checkpoint(truncate);insert into t values('encrypted-marker')");
      let rejected=false;try{await keyed.backup("plaintext.db")}catch(e){rejected=e instanceof TypeError}
      await keyed.backup("plaintext.db",{key:null});
      const plain=new Database("plaintext.db");
      await plain.backup("encrypted.db",{key});
      const encrypted=new Database("encrypted.db",{key});
      const count=encrypted.query("select count(*) n from t").get().n;
      const abort=new AbortController();
      let aborted=false;
      try{await plain.backup("backup.db",{pagesPerStep:1,signal:abort.signal,onProgress:left=>{if(left)abort.abort()}})}
      catch(e){aborted=e.name==="AbortError"}
      const original=new Database("backup.db",{readonly:true});
      const kept=original.query("select count(*) n from a").get().n;
      original.close();plain.close();encrypted.close();
      return [progress,n,rejected,count,aborted,kept]
    `,
      ),
    ).toEqual([true, 2, true, 2, true, 2]);
    for (const suffix of ["", "-wal"]) {
      const bytes = readFileSync(join(root, "host/profile/data/keyed.db" + suffix));
      expect(bytes.length).toBeGreaterThan(100);
      expect(bytes.includes("encrypted-marker")).toBe(false);
    }
    expect(
      await evaluate(
        app,
        `
      keyed.rekey(null);keyed.close();
      const root=${JSON.stringify(root.replaceAll("\\", "/"))};
      const db=new Database(root+"/granted/file.db");
      const denied=root+"/other.db";
      const err=f=>{try{f()}catch(e){return [e.name,e.code]}}
      const output=[err(()=>new Database(denied)),err(()=>db.run("attach ? as remote",denied)),err(()=>db.run("vacuum into ?",denied)),err(()=>new Database("file:x?vfs=unix"))[0]];
      db.close();return output
    `,
      ),
    ).toEqual([
      ["NotAllowedError", "EFORBIDDEN"],
      ["SQLiteError", "SQLITE_PERM"],
      ["SQLiteError", "SQLITE_PERM"],
      "TypeError",
    ]);
    expect(
      await evaluate(
        app,
        `
      const db=globalThis.writer=new Database("workers.db",{busyTimeout:5000});
      db.run("create table t(n)");
      const w=worker(); const wait=()=>new Promise((resolve,reject)=>{w.onmessage=e=>resolve(e.data);w.onerror=()=>reject(Error("worker failed"))});
      const written=wait();w.postMessage("write");
      for(let i=0;i<50;i++)db.run("insert into t values(?)",i);
      await written;
      const n=db.query("select count(*) n from t").get().n;
      const running=wait();w.postMessage("interrupt");await running;w.terminate();
      db.run("insert into t values(101)");
      db.run("begin immediate;insert into t values(102)");
      return n
    `,
      ),
    ).toBe(100);
    await app.eval("location.reload();1");
    await app.locator("#ready").waitFor();
    expect(
      await evaluate(
        app,
        `
      const db=new Database("workers.db",{busyTimeout:5000});
      db.run("insert into t values(103)");
      const n=db.query("select count(*) n from t").get().n;
      db.close();return n
    `,
      ),
    ).toBe(102);
    const { next } = await app.logs(0);
    await evaluate(
      app,
      `
      const db=new Database();
      const slow="with recursive c(n) as (values(0) union all select n+1 from c where n<300000) select sum(n) from c";
      db.run(slow);db.run(slow);db.close();return true
    `,
    );
    const { entries } = await app.logs(next);
    expect(entries.filter((e) => e.text.includes("slow-query"))).toHaveLength(1);
  } finally {
    await app?.close();
    for (let attempt = 0; ; attempt++) {
      try {
        await rm(root, { recursive: true, force: true });
        break;
      } catch (e) {
        if (attempt >= 30) throw e;
        await Bun.sleep(100);
      }
    }
  }
}, 120000);
