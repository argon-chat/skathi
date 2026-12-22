import { afterAll, expect, test } from "bun:test";
import { readFileSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { gunzipSync, gzipSync } from "node:zlib";
import { launch } from "../src/index";
import { controls, type HeapGroup } from "./_native-inspector";

const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  fetch(req) {
    if (new URL(req.url).pathname === "/large") return new Response("x".repeat(300000));
    return Response.json({ path: new URL(req.url).pathname, items: [1, 2] });
  },
});
const url = "http://127.0.0.1:" + server.port;
const target = await launch({ app: "hello", label: "native-panels" });
const inspector = await launch({ app: "devtools", inspector: target });
const ui = controls(inspector);
const panel = (panel: string) => ui.action("panel", { panel });
const section = (section: string) => ui.action("section", { section });
const tool = (request: Record<string, unknown>) => ui.action("tool", { request });
afterAll(async () => {
  server.stop(true);
  await inspector.close();
  await target.close();
});

test("Network streams, sorts and opens a captured exchange", async () => {
  await panel("Network");
  await target.eval('fetch("' + url + '/probe").then(r=>r.text());0');
  await ui.action("filter", { filter: "Fetch/XHR" });
  await ui.key("ctrl+f");
  await ui.type("/probe");
  const s = await ui.wait((s) => s.network.length === 1);
  await ui.action("sort", { column: "Status" });
  await ui.key("escape");
  await tool({ cmd: "net_detail", seq: s.network[0] });
  await ui.wait((s) => s.tools.data.net_detail?.entry.url === url + "/probe");
  expect((await ui.action("network-tab", { tab: "Response" })).tools.tab).toBe("Response");
  expect((await ui.key("escape")).tools.detail).toBeNull();
}, 40000);

test("Network caps the preview without consuming the application response", async () => {
  await target.eval(
    `globalThis.__largeLength=0;fetch("${url}/large",{method:"POST",body:"probe"}).then(r=>r.text()).then(s=>__largeLength=s.length);0`,
  );
  const deadline = Date.now() + 10000;
  while (!(await target.eval("__largeLength")) && Date.now() < deadline) await Bun.sleep(50);
  expect(await target.eval("__largeLength")).toBe(300000);
  const net: { entries: { seq: number; url: string; source: string }[] } = await target.send("net");
  const row = net.entries.find((r) => r.url === url + "/large");
  expect(row?.source).toBe("main");
  const detail: {
    request: { body: { data: string } };
    response: { body: { stored: number; truncated: boolean } };
  } = await target.send("net_detail", { seq: row!.seq });
  expect(detail.request.body.data).toBe("probe");
  expect(detail.response.body.stored).toBe(256 * 1024);
  expect(detail.response.body.truncated).toBe(true);
}, 15000);

test("Performance records a marker and opens a frame", async () => {
  await panel("Performance");
  await ui.wait((s) => s.samples > 0);
  await tool({ cmd: "trace", op: "recording-start" });
  await ui.wait((s) => s.tools.data.trace?.recording === true);
  await tool({ cmd: "trace", op: "mark", label: "Probe" });
  await target.eval('document.querySelector(".mark").classList.toggle("trace-probe");0');
  await Bun.sleep(250);
  await tool({ cmd: "trace", op: "recording-stop" });
  const result = await ui.wait((s) => s.tools.data.trace?.recording === false && !!s.tools.data.frames?.frames.length);
  const frame = result.tools.data.frames!.frames.find((f) => f.marks?.includes("Probe"));
  expect(frame).toBeDefined();
  await tool({ cmd: "trace", op: "frame", frameId: frame!.id });
  await ui.wait((s) => !!s.tools.data.frame?.spans.length);
  expect((await ui.key("escape")).tools.data.frame).toBeUndefined();
}, 40000);

test("a recording is saved, opened beside the live one and opened without an app", async () => {
  const path = join(inspector.slotDir, "saved.json.gz");
  await panel("Performance");
  await tool({ cmd: "trace", op: "recording-start" });
  await ui.wait((s) => s.tools.data.trace?.recording === true && s.recording.samples > 0);
  await tool({ cmd: "trace", op: "mark", label: "Saved" });
  await target.eval('document.querySelector(".mark").classList.toggle("trace-saved");0');
  await Bun.sleep(250);
  await tool({ cmd: "trace", op: "recording-stop" });
  const live = await ui.wait(
    (s) => s.tools.data.trace?.recording === false && s.perf.frames > 0 && s.perf.spans > 0 && s.recording.samples > 0,
  );
  await ui.action("recording", { op: "save", path });
  expect((await ui.wait((s) => s.recording.failed !== null)).recording.failed).toBe(false);

  const saved = JSON.parse(gunzipSync(readFileSync(path)).toString());
  expect(saved.frames).toHaveLength(live.perf.frames);
  const frames: { spanCount: number; marks?: string[] }[] = saved.frames;
  expect(frames.some((f) => f.marks?.includes("Saved"))).toBe(true);
  expect(saved.spans).toHaveLength(frames.reduce((n, f) => n + f.spanCount, 0));
  expect(saved.samples).toHaveLength(live.recording.samples);

  await ui.action("recording", { op: "open", path });
  const opened = await ui.wait((s) => s.recording.file !== null);
  expect(opened.perf.frames).toBe(live.perf.frames);
  expect((await ui.action("recording", { op: "close" })).recording.file).toBeNull();
  expect((await ui.state()).perf.frames).toBe(live.perf.frames);

  const damaged = join(inspector.slotDir, "damaged.json.gz");
  writeFileSync(damaged, readFileSync(path).subarray(0, 400));
  const newer = join(inspector.slotDir, "newer.json.gz");
  writeFileSync(newer, gzipSync(JSON.stringify({ ...saved, version: saved.version + 1, frames: "changed" })));
  for (const file of [damaged, newer]) {
    await ui.action("recording", { op: "open", path: file });
    const refused = await ui.wait((s) => !s.recording.loading && s.recording.failed === true);
    expect(refused.recording.file).toBeNull();
    expect(refused.perf.frames).toBe(live.perf.frames);
  }

  const viewer = await launch({ app: "devtools", inspector: "standalone", args: ["--recording", path] });
  try {
    const alone = await controls(viewer).wait((s) => s.recording.file !== null);
    expect(alone.panel).toBe("Performance");
    expect(alone.perf.frames).toBe(live.perf.frames);
    expect(alone.recording.samples).toBe(live.recording.samples);
  } finally {
    await viewer.close();
  }
}, 60000);

test("Memory keeps allocation snapshots available independently of region support", async () => {
  await panel("Memory");
  const s = await ui.wait((s) => !!s.tools.data.mem && !!s.tools.data.allocations);
  if (s.tools.data.mem?.supported !== false) {
    await tool({ cmd: "mem", gc: true, regions: true });
    await ui.wait((s) => !!s.tools.data.mem?.gc);
  }
  if (s.tools.data.allocations?.available) {
    await tool({ cmd: "allocations", op: "start" });
    await ui.wait((s) => s.tools.data.allocations?.recording === true);
    await tool({ cmd: "allocations", op: "snapshot" });
    await tool({ cmd: "allocations", op: "stop" });
    await ui.wait((s) => s.tools.data.allocations?.recording === false);
  }
}, 40000);

test("Memory takes heap snapshots, compares them and shows what keeps an object alive", async () => {
  await panel("Memory");
  const heap = (op: string, args: Record<string, unknown> = {}) => ui.action("heap", { op, ...args });
  const take = async (count: number) => {
    await ui.wait((s) => !s.heap.busy);
    await heap("take");
    return ui.wait((s) => s.heap.shots.length === count && !s.heap.busy);
  };
  await heap("open");
  await target.eval(
    `class ProbeRow{constructor(i){this.tags=[i]}}globalThis.ProbeRow=ProbeRow;
     globalThis.heapProbe={rows:Array.from({length:20},(_,i)=>new ProbeRow(i))};0`,
  );
  const first = await take(1);
  expect(first.heap.shots[0]).toMatchObject({ source: "main" });
  const before = first.heap.groups.find((g) => g.name === "ProbeRow")!;
  expect(before.count).toBe(20);
  expect(before.retained).toBeGreaterThan(before.size);

  await target.eval(
    `heapProbe.rows.splice(0,5);heapProbe.rows.push(...Array.from({length:12},(_,i)=>new ProbeRow(i)));
     {const figure=document.createElement("figure");figure.appendChild(document.createElement("figcaption"));
     heapProbe.nodes=new Map([["figure",figure]])}
     document.body.appendChild(document.createElement("output")).id="heap-attached";0`,
  );
  const second = await take(2);
  expect(second.heap.groups.find((g) => g.name === "ProbeRow")?.count).toBe(27);

  await heap("base", { snapshot: 0 });
  const compared = await ui.wait((s) => !s.heap.busy && s.heap.groups.some((g) => g.change));
  expect(compared.heap.groups.find((g) => g.name === "ProbeRow")?.change).toMatchObject({ added: 12, removed: 5 });
  await heap("expand", { name: "ProbeRow" });
  const added = await ui.wait((s) => s.heap.objects.length > 0);
  expect(added.heap.total).toBe(12);
  await heap("object", { node: added.heap.objects[0]!.node });
  const held = await ui.wait((s) => s.heap.selected !== null);
  expect(held.heap.paths[0]).toMatch(/\.heapProbe\.rows\[\d+\]$/);
  expect((await ui.key("escape")).heap.selected).toBeNull();

  await heap("detached");
  const detached = await ui.wait((s) => !s.heap.busy && s.heap.groups.some((g) => g.name === "figure"));
  expect(detached.heap.groups.some((g) => g.name === "figcaption")).toBe(true);
  expect(detached.heap.groups.some((g) => g.name === "output")).toBe(false);

  await heap("expand", { name: "figure" });
  const figure = await ui.wait((s) => s.heap.objects.length === 1);
  await heap("object", { node: figure.heap.objects[0]!.node });
  const inMap = await ui.wait((s) => s.heap.selected !== null);
  expect(inMap.heap.paths[0]).toEndWith('.heapProbe.nodes.get("figure")');

  await ui.key("ctrl+f");
  await ui.type("figc");
  await ui.wait((s) => s.heap.groups.length === 1 && s.heap.groups[0]!.name === "figcaption");
  await ui.key("escape");

  await target.eval(`document.querySelector("#heap-attached").remove();delete globalThis.heapProbe;0`);
  expect((await heap("delete")).heap.shots).toHaveLength(0);
  const left: { snapshots: unknown[] } = await target.send("heap", { op: "list" });
  expect(left.snapshots).toHaveLength(0);
  await heap("overview");
}, 60000);

test("heap snapshots reach workers and isolates", async () => {
  const code = "globalThis.kept=Array.from({length:7},()=>new (class InnerProbe{}));";
  const summary = async (source: string) => {
    const { id }: { id: number } = await target.send("heap", { op: "take", source });
    const { groups }: { groups: HeapGroup[] } = await target.send("heap", { op: "summary", snapshot: id, limit: 1000 });
    return groups.find((g) => g.name === "InnerProbe")?.count;
  };
  const until = async <T>(what: string, get: () => Promise<T | undefined>): Promise<T> => {
    for (const end = Date.now() + 15000; Date.now() < end; await Bun.sleep(50)) {
      const found = await get();
      if (found) return found;
    }
    throw new Error(`Timed out: ${what}`);
  };
  const sources = (): Promise<string[]> => target.send("sources");
  const appeared = (before: string[]) =>
    until("a new source", async () => (await sources()).find((s) => !before.includes(s)));

  let before = await sources();
  await target.eval(
    `globalThis.heapWorker=new Worker(URL.createObjectURL(new Blob([${JSON.stringify(code)}],{type:"text/javascript"})));0`,
  );
  expect(await summary(await appeared(before))).toBe(7);
  await target.eval("heapWorker.terminate();0");

  for (const level of ["vm", "process"]) {
    before = await sources();
    // An evaluated task may run for far less time than a snapshot is allowed to take.
    await target.eval(
      `globalThis.heapIsolate=null;__sk_std.isolator.isolator.create({level:"${level}",limits:{taskTime:400}})
        .then(async i=>{await i.evaluate(${JSON.stringify(code + "0")});heapIsolate=i});0`,
    );
    await until("the isolate", () => target.eval("!!heapIsolate"));
    expect(await summary(await appeared(before))).toBe(7);
    await target.eval(`heapIsolate.evaluate("kept.length").then(n=>globalThis.heapAlive=n);0`);
    await until("an answer after the snapshot", () => target.eval("globalThis.heapAlive===7"));
    await target.eval("heapIsolate.terminate();delete globalThis.heapAlive;0");
  }

  await expect(target.send("heap", { op: "take", source: "worker:99999" })).rejects.toThrow();
  await expect(target.send("heap", { op: "summary", snapshot: 99999 })).rejects.toThrow();
  await target.send("heap", { op: "clear" });
}, 60000);

test("an inspector that disconnects during a heap snapshot leaves none behind", async () => {
  await target.send("heap", { op: "clear" });
  const { port, token }: { port: number; token: string } = JSON.parse(
    readFileSync(join(target.slotDir, "devtools.json"), "utf8"),
  );
  const line = (request: Record<string, unknown>) => JSON.stringify({ token, ...request }) + "\n";
  const take = line({ cmd: "heap", op: "take" });
  await new Promise<void>((done, fail) => {
    const socket = connect({ host: "127.0.0.1", port }, () => socket.write(line({ sub: ["status"] }) + take + take));
    let text = "";
    socket.on("data", (data) => {
      text += data.toString();
      if (!text.includes('"pauseMs"')) return;
      socket.destroy();
      done();
    });
    socket.on("error", fail);
  });
  // `list` is answered without the main thread, which has to drop them on its own.
  const held = async () => (await target.send("heap", { op: "list" })).snapshots.length;
  for (const end = Date.now() + 10000; (await held()) && Date.now() < end;) await Bun.sleep(50);
  await Bun.sleep(500);
  expect(await held()).toBe(0);
}, 30000);

test("Application edits storage and loads runtime sections", async () => {
  await panel("Application");
  for (const area of ["local", "session"] as const) {
    await section(area === "local" ? "Local storage" : "Session storage");
    await tool({ cmd: "storage", area, op: "set", key: "panel-test", value: "42" });
    await ui.wait((s) => !!s.tools.data[area]?.entries.some((e) => e.key === "panel-test" && e.value === "42"));
    await tool({ cmd: "storage", area, op: "remove", key: "panel-test" });
    await ui.wait((s) => !s.tools.data[area]?.entries.some((e) => e.key === "panel-test"));
  }
  await section("Windows");
  const { window } = await ui.state();
  await tool({ cmd: "screenshot", window });
  await ui.wait((s) => !!s.tools.data.screenshot?.path);
  await ui.key("escape");
  await section("Power holds");
  await ui.wait((s) => !!s.tools.data.power?.holds);
  await section("Permissions");
  await ui.wait((s) => !!s.tools.data.permissions?.states);
  await section("Dialogs");
  await ui.wait((s) => !!s.tools.data.dialog);
  await section("Media");
  for (const value of ["portrait", "system"]) {
    await tool({ cmd: "media", feature: "orientation", value });
    await ui.wait((s) => s.tools.media.orientation === value);
  }
  await section("Effects");
  await ui.wait((s) => !!s.tools.data.effects?.nodes);
  const node = (await target.query(".mark")).nodes[0]!.id;
  await tool({ cmd: "effects", op: "node", node });
  await ui.wait((s) => s.tools.data.node?.id === node);
  await tool({ cmd: "effects", op: "set", node, value: "none" });
  await ui.wait((s) => s.tools.data.node?.overridden === true);
  await tool({ cmd: "effects", op: "reset", node });
  await ui.wait((s) => s.tools.data.node?.overridden === false);
  await section("GPU shaders");
  await ui.wait((s) => !!s.tools.data.shaders);
}, 40000);

test("IndexedDB schema, cursor edit and delete", async () => {
  await target.eval(
    `(()=>{const r=indexedDB.open("native-panel",1);r.onupgradeneeded=()=>r.result.createObjectStore("sample");r.onsuccess=()=>{const tx=r.result.transaction("sample","readwrite");tx.objectStore("sample").put("before",1);tx.oncomplete=()=>{r.result.close();console.log("idb-ready")}}})();0`,
  );
  await ui.wait((s) => s.lines.some((l) => l.text === "idb-ready"));
  await panel("Application");
  await section("IndexedDB");
  const database = "native-panel",
    store = "sample";
  await ui.wait((s) => !!s.tools.data.indexeddb?.databases.some((d) => d.name === database));
  await tool({ cmd: "indexeddb", op: "schema", database });
  await ui.wait((s) => !!s.tools.data.schema?.stores.some((d) => d.name === store));
  await tool({ cmd: "indexeddb", op: "records", database, store });
  await ui.wait((s) => s.tools.data.records?.records[0]?.value.preview === "before");
  await tool({ cmd: "idb-edit", op: "set", database, store, key: "1", value: '"after"' });
  await ui.wait((s) => s.tools.data.records?.records[0]?.value.preview === "after");
  await tool({ cmd: "idb-edit", op: "remove", database, store, key: "1" });
  await ui.wait((s) => s.tools.data.records?.records.length === 0);
}, 50000);

test("Console and Network share a worker or isolate target", async () => {
  await panel("Console");
  await target.eval(
    `globalThis.__inspected=new Worker(URL.createObjectURL(new Blob(['globalThis.answer=41;console.log("worker-start",{values:[1,2]});'],{type:"text/javascript"})));0`,
  );
  const mixed = await ui.wait((s) => s.lines.some((l) => l.text.includes("worker-start")));
  const worker = mixed.lines.find((l) => l.text.includes("worker-start"))!;
  expect(worker.source).toStartWith("worker:");
  const path = "log/" + worker.seq + "/0";
  expect((await ui.action("object", { path })).objects).toContain(path);
  await ui.action("source", { source: worker.source });
  await ui.type('fetch("' + url + '/worker").catch(()=>{});answer+1');
  await ui.key("enter");
  const filtered = await ui.wait((s) => s.lines.some((l) => l.kind === "result" && l.text === "42"));
  expect(filtered.lines.every((l) => l.source === worker.source)).toBe(true);
  await panel("Network");
  await ui.wait((s) => s.network.length > 0);
  await ui.action("source", { source: "" });
  await panel("Console");
  await target.eval(
    `__inspected.terminate();__sk_std.isolator.isolator.create({level:"vm",net:{fetch:["${url}/*"]}}).then(i=>{globalThis.__iso=i;return i.evaluate('globalThis.answer=72;console.log("isolate-start")')});0`,
  );
  const ready = await ui.wait((s) => s.lines.some((l) => l.text.includes("isolate-start")));
  const source = ready.lines.find((l) => l.text.includes("isolate-start"))!.source;
  expect(source).toStartWith("isolate:");
  await ui.action("source", { source });
  await ui.type("answer+1");
  await ui.key("enter");
  await ui.wait((s) => s.lines.some((l) => l.kind === "result" && l.text === "73" && l.source === source));
  await ui.type('fetch("' + url + '/isolate").then(r=>r.status)');
  await ui.key("enter");
  await panel("Network");
  const isolateNet = await ui.wait((s) => s.network.length > 0);
  await tool({ cmd: "net_detail", seq: isolateNet.network[0] });
  await ui.wait((s) => !!s.tools.data.net_detail?.response?.body?.data?.includes("/isolate"));
  await target.eval("__iso.terminate();0");
}, 60000);
