import { afterAll, expect, test } from "bun:test";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer, type AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ARTIFACTS_DIR, launch } from "../src/index";
import { controls } from "./_native-inspector";

/** Sends the first half of a body, and at `release()` the rest or the end of the connection. */
let release = () => {};
const half = JSON.stringify({ items: "x".repeat(2000) });
const halves = createServer((socket) => {
  socket.on("error", () => {});
  socket.on("data", (data) => {
    const part = `${half.length.toString(16)}\r\n${half}\r\n`;
    socket.write(`HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\n\r\n${part}`);
    release = () => (data.includes("/cut") ? socket.end() : socket.write(`${part}0\r\n\r\n`));
  });
});
await new Promise<void>((ready) => halves.listen(0, "127.0.0.1", ready));

const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  fetch(req, server) {
    const { pathname } = new URL(req.url);
    if (pathname === "/live") return server.upgrade(req) ? undefined : new Response("no", { status: 400 });
    return Response.json(
      { path: pathname, items: [1, 2] },
      { headers: { "set-cookie": "sid=s3cret; Path=/", "x-auth-token": "s3cret" } },
    );
  },
  websocket: {
    message(ws, message) {
      ws.send(message);
    },
  },
});
const url = `http://127.0.0.1:${server.port}`;
const dir = mkdtempSync(join(tmpdir(), "sk-har-"));
const target = await launch({ app: "hello", label: "dt-network" });
const inspector = await launch({ app: "devtools", inspector: target, label: "dt-network-ui" });
const ui = controls(inspector);
const tool = (request: Record<string, unknown>) => ui.action("tool", { request });

afterAll(async () => {
  server.stop(true);
  halves.close();
  await inspector.close();
  await target.close();
  rmSync(dir, { recursive: true, force: true });
});

/** What a promise in the app settles with, as text; a rejection reads `failed`. */
let calls = 0;
async function settle(js: string, timeout = 10000): Promise<string> {
  const slot = `__settled${++calls}`;
  await target.eval(`Promise.resolve(${js}).then((v) => (${slot} = String(v)), () => (${slot} = "failed")); 0`);
  const until = Date.now() + timeout;
  while (Date.now() < until) {
    const value = await target.eval(`globalThis.${slot} ?? null`);
    if (value !== null) return value as string;
    await Bun.sleep(25);
  }
  throw new Error(`${js} did not settle`);
}
const status = (path: string) => settle(`fetch("${url}${path}").then((r) => r.status)`);

test("throttling, offline and blocked URLs reach the app", async () => {
  await ui.wait((s) => s.rows.length > 0);
  await ui.action("panel", { panel: "Network" });
  expect(await status("/plain")).toBe("200");

  await tool({ cmd: "net_conditions", latency: 400 });
  await ui.wait((s) => s.traffic.conditions?.preset === "custom");
  const took = `(async () => { const t = Date.now(); await fetch("${url}/late"); return Date.now() - t; })()`;
  expect(Number(await settle(took))).toBeGreaterThanOrEqual(400);

  await tool({ cmd: "net_conditions", preset: "offline" });
  await ui.wait((s) => s.traffic.conditions?.preset === "offline");
  expect(await status("/offline")).toBe("failed");
  expect(await target.eval("navigator.onLine")).toBe(false);

  await tool({ cmd: "net_conditions", preset: "none" });
  await ui.action("block", { pattern: "/ads/*.js" });
  const blocked = await ui.wait((s) => s.traffic.conditions?.blocked.length === 1);
  expect(blocked.traffic.conditions?.preset).toBe("none");
  expect(await status("/ads/a.js")).toBe("failed");
  expect(await status("/plain.js")).toBe("200");
  await inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", "network-blocking.png"));
  await ui.action("block", { pattern: "/ads/*.js", on: false });
  await ui.wait((s) => s.traffic.conditions?.blocked.length === 0);
  expect(await status("/ads/a.js")).toBe("200");

  await tool({ cmd: "net_conditions", preset: "warp" });
  expect((await ui.wait((s) => s.errors[2] !== null)).traffic.conditions?.preset).toBe("none");
}, 60000);

test("an isolate in a process of its own keeps the real network", async () => {
  const isolates = "__sk_std.isolator.isolator";
  const inside = (level: string, path: string) =>
    settle(
      `(async () => {
        const isolate = await ${isolates}.create({ level: "${level}", net: { fetch: ["${url}/*"] } });
        try {
          return await isolate.evaluate(\`(async () => {
            const start = performance.now();
            const status = await fetch("${url}${path}").then((r) => r.status, () => "failed");
            return status + (performance.now() - start < 3000 ? " at once" : " late");
          })()\`);
        } finally {
          await isolate.terminate();
        }
      })()`,
      30000,
    );
  if (!(await target.eval(`${isolates}.supports("process").available`))) return;
  await tool({ cmd: "net_conditions", latency: 3000, block: "/blocked" });
  await ui.wait((s) => s.traffic.conditions?.blocked.length === 1);
  expect(await inside("process", "/iso")).toBe("200 at once");
  expect(await inside("process", "/blocked")).toBe("200 at once");
  expect(await inside("vm", "/iso")).toBe("200 late");
  await tool({ cmd: "net_conditions", preset: "offline", block: "" });
  await ui.wait((s) => s.traffic.conditions?.preset === "offline");
  expect(await inside("process", "/iso")).toBe("200 at once");
  expect(await inside("vm", "/iso")).toBe("failed at once");
  await tool({ cmd: "net_conditions", preset: "none" });
  await ui.wait((s) => s.traffic.conditions?.preset === "none");
}, 90000);

interface Row {
  seq: number;
  url: string;
  source: string;
  ms: number;
  received?: number;
  error?: string;
}
interface Detail {
  response: { body: { data: string; seen: number; total?: number; truncated: boolean; note?: string } };
  timing: { headersMs: number; bodyMs?: number; failedMs?: number };
}

test("a response shows how far it has come, then its size, time and preview", async () => {
  const isolates = "__sk_std.isolator.isolator";
  const url = `http://127.0.0.1:${(halves.address() as AddressInfo).port}`;
  let since = 0;
  const process = await target.eval(`${isolates}.supports("process").available`);
  const row = async (path: string, source: string, done: (row: Row) => boolean) => {
    for (const end = Date.now() + 10_000; Date.now() < end; await Bun.sleep(20)) {
      const { entries }: { entries: Row[] } = await target.send("net", { since });
      const found = entries.findLast((e) => e.url === url + path && e.source.startsWith(source));
      if (found && done(found)) return found;
    }
    throw new Error(`the row of ${path} did not change`);
  };
  const load = (path: string) => `fetch("${url}${path}").then((r) => r.text()).then((t) => t.length)`;
  const inside = (level: string, path: string) => `(async () => {
    const isolate = await ${isolates}.create({ level: "${level}", net: { fetch: ["${url}/*"] } });
    try { return await isolate.evaluate(${JSON.stringify(load(path))}); } finally { await isolate.terminate(); }
  })()`;
  const places: [string, (path: string) => string][] = [
    ["main", load],
    ["isolate", (path) => inside("vm", path)],
    ["isolate", (path) => inside("realm", path)],
  ];
  if (process) places.push(["isolate", (path) => inside("process", path)]);
  for (const [source, from] of places) {
    const length = settle(from("/halves"), 20_000);
    const loading = await row("/halves", source, (r) => r.received === half.length);
    const partly: Detail = await target.send("net_detail", { seq: loading.seq });
    expect(partly.response.body).toMatchObject({ data: half, seen: half.length, truncated: true });
    expect(partly.timing.bodyMs).toBeUndefined();
    await Bun.sleep(150);
    release();
    expect(await length).toBe(String(half.length * 2));
    const loaded = await row("/halves", source, (r) => r.seq === loading.seq && r.received === half.length * 2);
    const { response, timing }: Detail = await target.send("net_detail", { seq: loading.seq });
    expect(response.body).toMatchObject({ data: half + half, total: half.length * 2, truncated: false });
    expect(timing.bodyMs! - timing.headersMs).toBeGreaterThan(100);
    expect(loaded.ms).toBe(timing.bodyMs!);

    const cut = settle(from("/cut"), 20_000);
    await row("/cut", source, (r) => r.received === half.length);
    release();
    expect(await cut).toBe("failed");
    const failed = await row("/cut", source, (r) => r.error !== undefined);
    const broken: Detail = await target.send("net_detail", { seq: failed.seq });
    expect(broken.response.body).toMatchObject({ data: half, truncated: true });
    expect(broken.timing.failedMs).toBe(failed.ms);
    since = failed.seq + 1;
  }

  await tool({ cmd: "net_conditions", download: 100 });
  await ui.wait((s) => s.traffic.conditions?.preset === "custom");
  const slow = settle(load("/halves"), 20_000);
  await row("/halves", "main", (r) => r.received === half.length);
  release();
  expect(await slow).toBe(String(half.length * 2));
  const { seq, ms } = await row("/halves", "main", (r) => r.received === half.length * 2);
  expect(ms).toBeGreaterThan(150);
  await ui.wait((s) => s.network.includes(seq));
  await tool({ cmd: "net_conditions", preset: "none" });
  await ui.wait((s) => s.traffic.conditions?.preset === "none");

  const path = join(dir, "sizes.har");
  await ui.action("har", { op: "export", path, sensitive: true });
  await ui.wait((s) => s.traffic.notice?.includes("sizes.har") === true);
  const { log } = JSON.parse(readFileSync(path, "utf8")) as {
    log: { entries: { time: number; timings: { receive: number }; response: { content: { size: number } } }[] };
  };
  const entry = log.entries.findLast((e) => e.response.content.size === half.length * 2)!;
  expect(entry.time).toBe(ms);
  expect(entry.timings.receive).toBeGreaterThan(0);
}, 120_000);

test("the messages of a socket are listed as they come", async () => {
  await target.eval(`
    globalThis.__ws = new WebSocket("${url.replace("http", "ws")}/live");
    __ws.onopen = () => { __ws.send(JSON.stringify({ hello: [1, 2] })); __ws.send(new Uint8Array([1, 2, 255])); };
    0`);
  await ui.action("filter", { filter: "WS" });
  const { network } = await ui.wait((s) => s.network.length === 2);
  await tool({ cmd: "net_detail", seq: network[1] });
  await ui.action("network-tab", { tab: "Messages" });
  const first = await ui.wait((s) => s.traffic.frames.length === 4 && s.traffic.frames.every((f) => f.text !== "Blob"));
  const json = '{"hello":[1,2]}';
  expect(first.traffic.frames.map((f) => [f.sent, f.size, f.text])).toEqual([
    [true, json.length, json],
    [true, 3, "01 02 ff"],
    [false, json.length, json],
    [false, 3, "01 02 ff"],
  ]);
  await target.eval('__ws.send("later"); 0');
  const later = await ui.wait((s) => s.traffic.frames.length === 6);
  expect(later.traffic.frames[5]).toMatchObject({ n: 6, sent: false, text: "later" });
  await ui.action("message", { n: 3 });
  await inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", "network-messages.png"));

  const { next }: { next: number } = await target.send("net_frames", { seq: network[1] });
  expect(next).toBe(7);
  await expect(target.send("net_frames", { seq: 1 })).rejects.toThrow();
}, 40000);

test("an export leaves credentials out and opens again as an archive", async () => {
  const headers = '{ authorization: "Bearer s3cret", accept: "*/*" }';
  await settle(`fetch("${url}/private?token=s3cret&page=2", { headers: ${headers} }).then((r) => r.text())`);
  const save = async (name: string, sensitive: boolean) => {
    const path = join(dir, name);
    await ui.action("har", { op: "export", path, sensitive });
    await ui.wait((s) => s.traffic.notice?.includes(name) === true);
    return readFileSync(path, "utf8");
  };
  expect(await save("full.har", true)).toContain("Bearer s3cret");
  const clean = await save("clean.har", false);
  expect(clean).not.toContain("s3cret");
  const { log } = JSON.parse(clean) as {
    log: { entries: { request: { url: string }; _webSocketMessages?: unknown[] }[] };
  };
  expect(log.entries.find((e) => e.request.url.includes("/private"))!.request.url).toEndWith("?token=&page=2");
  expect(log.entries.filter((e) => e._webSocketMessages).map((e) => e._webSocketMessages!.length)).toEqual([6]);

  await ui.action("har", { op: "import", path: join(dir, "clean.har") });
  const shown = await ui.wait((s) => s.traffic.archive !== null);
  expect(shown.traffic.archive).toEqual({ name: "clean.har", requests: log.entries.length, cut: [] });
  expect(shown.network.length).toBe(log.entries.length);
  const seq = log.entries.findIndex((e) => e._webSocketMessages) + 1;
  await tool({ cmd: "net_detail", seq });
  const socket = await ui.action("network-tab", { tab: "Messages" });
  expect(socket.traffic.frames.map((f) => f.text)).toContain("later");
  await inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", "network-archive.png"));
  const live = await ui.action("har", { op: "close" });
  expect(live.traffic.archive).toBeNull();
  await ui.action("har", { op: "import", path: join(dir, "missing.har") });
  await ui.wait((s) => s.errors[2]?.includes("missing.har") === true);
}, 40000);

test("the network is back when the inspector is gone", async () => {
  await tool({ cmd: "net_conditions", preset: "offline", block: "*" });
  await ui.wait((s) => s.traffic.conditions?.preset === "offline");
  expect(await target.eval("navigator.onLine")).toBe(false);
  await inspector.close();
  const until = Date.now() + 5000;
  while ((await target.eval("navigator.onLine")) !== true && Date.now() < until) await Bun.sleep(50);
  expect(await status("/after")).toBe("200");
}, 30000);
