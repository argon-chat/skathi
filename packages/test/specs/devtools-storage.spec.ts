import { afterAll, expect, test } from "bun:test";
import { rmSync } from "node:fs";
import { join } from "node:path";
import { appDataDir, launch, LINUX, REPO } from "../src/index";
import { controls } from "./_native-inspector";

const NAME = `sk-test-site-data-${process.pid}`;
const T = 60_000;

let served = 0;
const server = Bun.serve({
  port: 0,
  hostname: "127.0.0.1",
  fetch: () => new Response(`body ${++served}`, { headers: { "cache-control": "max-age=600" } }),
});
const app = await launch({
  app: "packages/test/fixtures/mic/src/main.ts",
  label: "dts-target",
  env: { SK_APP_NAME: NAME, SK_MEDIA_CAPTURE: "fake" },
});
const inspector = await launch({ app: "devtools", inspector: app, label: "dts-ui" });
const ui = controls(inspector);

afterAll(async () => {
  await inspector.close();
  await app.close();
  server.stop(true);
  for (let i = 0; ; i++) {
    try {
      rmSync(appDataDir(NAME), { recursive: true, force: true });
      break;
    } catch (e) {
      if (i >= 50) throw e;
      await Bun.sleep(100);
    }
  }
});

/** Runs an async function body in the app; `db(name)` opens a database. */
async function run<R>(body: string): Promise<R> {
  await app.eval(
    `globalThis.__out = null; (async () => {
      const wait = (r) => new Promise((ok, no) => { r.onsuccess = () => ok(r.result); r.onerror = () => no(r.error); });
      const db = (name) => { const r = indexedDB.open(name); return wait(r); };
      ${body}
    })().then((v) => { globalThis.__out = JSON.stringify({ v: v ?? null }); }, (e) => { globalThis.__out = JSON.stringify({ e: String(e) }); }); 0`,
  );
  const until = Date.now() + 15_000;
  for (;;) {
    const out = await app.eval("globalThis.__out");
    if (out) {
      const { v, e } = JSON.parse(String(out));
      if (e) throw new Error(e);
      return v;
    }
    if (Date.now() > until) throw new Error(`never settled: ${body}`);
    await Bun.sleep(20);
  }
}
/** A key that a parser which rounds in the last place misses. */
const FRACTION = "985.6906946328695";
const make = (name: string, hold = false) =>
  run(`const r = indexedDB.open(${JSON.stringify(name)}, 1);
    r.onupgradeneeded = () => { r.result.createObjectStore("a"); r.result.createObjectStore("b"); };
    const d = await wait(r);
    const tx = d.transaction(["a", "b"], "readwrite");
    tx.objectStore("a").put({ n: 1 }, 1);
    tx.objectStore("a").put("compound", ["k", new Date(5)]);
    tx.objectStore("a").put("binary", new Uint8Array([0, 255]));
    tx.objectStore("a").put("fraction", ${FRACTION});
    tx.objectStore("b").put("kept", "x");
    await new Promise((ok) => { tx.oncomplete = ok; });
    ${hold ? "globalThis.__held = d" : "d.close()"}; return 0`);
const names = () => run<string[]>("return (await indexedDB.databases()).map((d) => d.name).sort()");
const counts = (name: string) =>
  run<number[]>(`const d = await db(${JSON.stringify(name)}); const tx = d.transaction(["a", "b"]);
    const n = [await wait(tx.objectStore("a").count()), await wait(tx.objectStore("b").count())]; d.close(); return n`);
const fetched = () => run<string>(`return (await fetch(${JSON.stringify(String(server.url))})).text()`);
const send = (request: Record<string, unknown>) => ui.action("tool", { request });
const ctl = async (...args: string[]) => {
  const child = Bun.spawn(
    [process.execPath, join(REPO, "packages/cli/devtools/ctl.ts"), "--dist", app.slotDir, ...args],
    { stdout: "pipe", stderr: "pipe", windowsHide: true },
  );
  const [out, code] = await Promise.all([new Response(child.stdout).text(), child.exited]);
  return { out, code };
};

test(
  "records of every kind of key, a store and a database can be deleted",
  async () => {
    await make("one");
    await ui.action("panel", { panel: "Application" });
    await ui.action("section", { section: "IndexedDB" });
    await send({ cmd: "indexeddb", op: "schema", database: "one" });
    await send({ cmd: "indexeddb", op: "records", database: "one", store: "a" });
    await ui.wait((s) => s.tools.data.records?.records.length === 4);

    const edit = (op: string, more: Record<string, unknown>) =>
      send({ cmd: "idb-edit", op, database: "one", store: "a", ...more });
    await edit("set", { key: "1", value: '{"n":2}' });
    await edit("remove", { key: '["k",{"date":5}]' });
    await ui.wait((s) => s.tools.data.records?.records.length === 3);
    await edit("remove", { key: FRACTION });
    await ui.wait((s) => s.tools.data.records?.records.length === 2);
    await edit("remove", { key: '{"binary":"00ff"}' });
    await ui.wait((s) => s.tools.data.records?.records.length === 1);
    expect(
      await run(
        `const d = await db("one"); const v = await wait(d.transaction("a").objectStore("a").get(1)); d.close(); return v`,
      ),
    ).toEqual({ n: 2 });

    await edit("clear", {});
    await ui.wait((s) => s.tools.data.records?.records.length === 0);
    expect(await counts("one")).toEqual([0, 1]);
    await send({ cmd: "idb-edit", op: "delete", database: "one" });
    await ui.wait((s) => s.tools.data.indexeddb?.databases.length === 0);
    expect(await names()).toEqual([]);
  },
  T,
);

test(
  "a database the app keeps open is reported, and goes once the app closes it",
  async () => {
    await make("held", true);
    const { out, code } = await ctl("idb-edit", "delete", "held");
    expect(code).not.toBe(0);
    expect(out).not.toBe("true");
    await app.eval("__held.close(); 0");
    const until = Date.now() + 5000;
    while ((await names()).length && Date.now() < until) await Bun.sleep(50);
    expect(await names()).toEqual([]);
  },
  T,
);

test(
  "an edit that waits for a transaction of the app gives up and leaves the data",
  async () => {
    await make("stuck", true);
    await app.eval(`globalThis.__stop = false; (() => {
      const store = __held.transaction("a", "readwrite").objectStore("a");
      const again = () => { if (!globalThis.__stop) store.get(1).onsuccess = again; };
      again();
    })(); 0`);
    expect((await ctl("--timeout", "20000", "idb-edit", "clear", "stuck", "a")).code).not.toBe(0);
    await app.eval("__stop = true; 0");
    expect(await counts("stuck")).toEqual([4, 1]);
    await app.eval("__held.close(); 0");
    expect((await ctl("idb-edit", "delete", "stuck")).code).toBe(0);
  },
  T,
);

test(
  "Clear site data asks first and clears only what was chosen",
  async () => {
    await make("two");
    await make("three");
    await app.eval('localStorage.setItem("k", "v"); sessionStorage.setItem("k", "v"); 0');
    const body = await fetched();
    expect(await fetched()).toBe(body);
    if (!LINUX) {
      await app.eval("__SK_TEST_MIC__.open(), 0");
      await app.chooseDialog((await app.waitForQuestion(10_000)).id, 0);
      while ((await app.permissions()).decisions.length === 0) await Bun.sleep(20);
    }

    await ui.action("panel", { panel: "Application" });
    const asked = await ui.palette("Clear site data");
    expect(asked.confirm?.may).toBe(true);
    await ui.key("escape");
    expect((await names()).length).toBe(2);

    await ui.palette("Clear site data");
    expect((await ui.action("clear-choice", { choice: "storage" })).confirm?.request.storage).toBe(false);
    await ui.action("section", { section: "IndexedDB" });
    await ui.wait((s) => s.tools.data.indexeddb?.databases.length === 2);
    const after = await ui.action("accept");
    expect(after.popovers).toEqual([]);
    const done = await ui.wait((s) => s.tools.data.indexeddb?.databases.length === 0);
    expect(done.errors[5]).toBeNull();
    expect(await names()).toEqual([]);
    expect((await app.permissions()).decisions).toEqual([]);
    expect(await fetched()).not.toBe(body);
    expect(await app.eval('localStorage.getItem("k") + sessionStorage.getItem("k")')).toBe("vv");
  },
  T,
);

test(
  "clearing empties a database the app keeps open and leaves it to the app",
  async () => {
    await make("busy", true);
    await ui.palette("Clear site data");
    await ui.action("accept");
    const held = () =>
      run<number[]>(`const tx = __held.transaction(["a", "b"]);
        return [await wait(tx.objectStore("a").count()), await wait(tx.objectStore("b").count())]`);
    const until = Date.now() + 5000;
    while ((await held()).some((n) => n > 0) && Date.now() < until) await Bun.sleep(50);
    expect(await held()).toEqual([0, 0]);
    expect(await app.eval("localStorage.length + sessionStorage.length")).toBe(0);

    const cleared = await ctl("clear-data", "indexeddb");
    expect(cleared.code).toBe(0);
    expect(JSON.parse(cleared.out)).toEqual({ cleared: ["indexeddb"], databases: [], emptied: ["busy"], failed: [] });
    expect((await ui.wait((s) => s.confirm === null)).errors[5]).toBeNull();

    await run(`await wait(__held.transaction("a", "readwrite").objectStore("a").put("later", 1)); return 0`);
    expect(await counts("busy")).toEqual([1, 0]);
    await app.eval("__held.close(); 0");
    expect(await counts("busy")).toEqual([1, 0]);
    expect(await names()).toEqual(["busy"]);
    expect(JSON.parse((await ctl("clear-data", "indexeddb")).out).databases).toEqual(["busy"]);
    expect(await names()).toEqual([]);

    await app.eval('localStorage.setItem("k", "v"); 0');
    const { out, code } = await ctl("clear-data", "storage", "caches");
    expect(code).toBe(0);
    expect(JSON.parse(out)).toEqual({ cleared: ["storage", "caches"], databases: [], emptied: [], failed: [] });
    expect(await app.eval("localStorage.length")).toBe(0);
    expect((await ctl("clear-data")).code).not.toBe(0);
  },
  T,
);
