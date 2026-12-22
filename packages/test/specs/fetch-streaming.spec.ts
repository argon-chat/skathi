import { afterAll, expect, test } from "bun:test";
import { createServer, type Socket } from "node:net";
import { constants, deflateRawSync, gzipSync } from "node:zlib";
import { launch } from "../src/index";

const PIECES = ["one ", "two ", "three"];
const HUGE = 2 ** 31;
const TURNS = 200;
const CHUNKED = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n";

/** The sockets that serve a path, and how many bytes of a body went out on it. */
const live = new Map<string, Set<Socket>>();
let sent = 0;
/** Lets the next piece of a gated body go. */
const gates = new Map<string, () => void>();

const chunk = (data: Uint8Array | string) =>
  Buffer.concat([Buffer.from(`${Buffer.byteLength(data).toString(16)}\r\n`), Buffer.from(data), Buffer.from("\r\n")]);

async function gated(socket: Socket, id: string, pieces: (Uint8Array | string)[]) {
  for (const piece of pieces) {
    socket.write(chunk(piece));
    await new Promise<void>((next) => gates.set(id, next));
  }
  socket.write("0\r\n\r\n");
}

/** One gzip stream, cut where each piece ends. */
function gzipPieces(): Buffer[] {
  const trailer = gzipSync(PIECES.join("")).subarray(-8);
  const parts = PIECES.map((piece, i) =>
    deflateRawSync(piece, { finishFlush: i < PIECES.length - 1 ? constants.Z_SYNC_FLUSH : constants.Z_FINISH }),
  );
  parts[0] = Buffer.concat([Buffer.from([31, 139, 8, 0, 0, 0, 0, 0, 0, 255]), parts[0]!]);
  parts.push(Buffer.concat([parts.pop()!, trailer]));
  return parts;
}

function huge(socket: Socket) {
  const block = Buffer.alloc(1 << 16);
  let left = HUGE;
  const more = () => {
    while (left > 0 && !socket.destroyed) {
      left -= block.length;
      sent += block.length;
      if (!socket.write(block)) return void socket.once("drain", more);
    }
  };
  more();
}

async function answer(socket: Socket, target: string) {
  const [path = "", id = ""] = target.split("?");
  const kept = live.get(path) ?? new Set();
  live.set(path, kept.add(socket));
  socket.on("close", () => kept.delete(socket));
  switch (path) {
    case "/next":
      gates.get(id)?.();
      return socket.write("HTTP/1.1 204 No Content\r\n\r\n");
    case "/slow":
      socket.write(CHUNKED + "\r\n");
      return gated(socket, id, PIECES);
    case "/turns":
      socket.write(CHUNKED + "\r\n");
      return gated(socket, id, Array<string>(TURNS).fill("turn"));
    case "/gzip":
      socket.write(CHUNKED + "Content-Encoding: gzip\r\n\r\n");
      return gated(socket, id, gzipPieces());
    case "/stalled":
      return socket.write(CHUNKED + "\r\n" + chunk("first").toString());
    case "/broken":
      return socket.end(CHUNKED + "\r\n" + chunk("first").toString());
    case "/short":
      return socket.end("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nfirst");
    case "/cut": {
      const whole = gzipSync("first ".repeat(1000));
      const part = whole.subarray(0, whole.length - 6);
      socket.write(`HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: ${part.length}\r\n\r\n`);
      return socket.write(part);
    }
    case "/huge":
      socket.write(`HTTP/1.1 200 OK\r\nContent-Length: ${HUGE}\r\n\r\n`);
      return huge(socket);
    case "/silent":
      return;
    default:
      return socket.write("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nsmall");
  }
}

const server = createServer((socket) => {
  let request = "";
  socket.on("error", () => {});
  socket.on("data", (data) => {
    request += data.toString("latin1");
    for (let end = request.indexOf("\r\n\r\n"); end >= 0; end = request.indexOf("\r\n\r\n")) {
      const target = request.split(" ")[1] ?? "";
      request = request.slice(end + 4);
      void answer(socket, target);
    }
  });
});
await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
const origin = `http://127.0.0.1:${(server.address() as { port: number }).port}`;

const app = await launch({ app: "packages/test/apps/isolator/src/main.ts", label: "fetch-streaming" });
afterAll(async () => {
  await app.close();
  for (const sockets of live.values()) for (const socket of sockets) socket.destroy();
  server.close();
});

async function until(done: () => boolean, what: string) {
  for (const end = Date.now() + 10_000; Date.now() < end; await Bun.sleep(20)) if (done()) return;
  throw new Error(`${what} did not happen`);
}
const released = (path: string) => until(() => live.get(path)?.size === 0, `the end of the connection for ${path}`);

/** Evaluates `source`, the body of an async function, in the app. */
async function run(source: string, timeout = 40_000): Promise<unknown> {
  await app.eval(`globalThis.__streamed = null; (async () => { ${source} })().then(
    (value) => (globalThis.__streamed = JSON.stringify({ value })),
    (e) => (globalThis.__streamed = JSON.stringify({ error: String(e?.stack ?? e) + String(e) }))); 0`);
  for (const end = Date.now() + timeout; Date.now() < end; await Bun.sleep(20)) {
    const raw = await app.eval("globalThis.__streamed ?? null");
    if (raw === null) continue;
    const { value, error } = JSON.parse(String(raw)) as { value?: unknown; error?: string };
    if (error !== undefined) throw new Error(error);
    return value;
  }
  throw new Error("The app did not answer");
}

type Place = "app" | "worker" | "vm" | "realm" | "process";
const PLACES: Place[] = ["app", "worker", "vm", "realm", "process"];

/** Opens `place` as `__place`, with `eval(source)` for an async function's body and `end()`. */
const open = (place: Place) => {
  if (place === "app")
    return `globalThis.__place = { eval: (s) => (0, eval)("(async () => {" + s + "})()"), end: () => {} };`;
  if (place === "worker")
    return `
      const source = 'onmessage = (e) => (0, eval)("(async () => {" + e.data + "})()").then(' +
        '(value) => postMessage({ value }), (e) => postMessage({ error: String(e) }));';
      const worker = new Worker(URL.createObjectURL(new Blob([source], { type: "text/javascript" })));
      globalThis.__place = {
        eval: (s) => new Promise((resolve, reject) => {
          worker.onmessage = ({ data }) => ("error" in data ? reject(new Error(data.error)) : resolve(data.value));
          worker.onerror = (e) => reject(new Error(e.message));
          worker.postMessage(s);
        }),
        end: () => worker.terminate(),
      };`;
  return `
    const isolate = await __SK_TEST_ISOLATION__.isolator.create({
      level: ${JSON.stringify(place)}, net: { fetch: ["${origin}/*"] },
    });
    globalThis.__place = { eval: (s) => isolate.evaluate("(async () => {" + s + "})()"), end: () => isolate.terminate() };`;
};
const inside = (source: string) => run(`return __place.eval(${JSON.stringify(source)})`);

const HELPERS = `
  const get = (path, init) => fetch("${origin}" + path, init);
  const text = (bytes) => new TextDecoder().decode(bytes);
  const failure = (promise) => promise.then(() => "none", (e) => e.name);`;

test.each(PLACES)(
  "a body streams, breaks and stops with its connection in: %s",
  async (place) => {
    await run(open(place));
    try {
      const pieces = (path: string) =>
        inside(`${HELPERS}
          const seen = [];
          for await (const bytes of (await get("${path}?${place}${path}")).body) {
            seen.push(text(bytes));
            await get("/next?${place}${path}");
          }
          return seen;`);
      expect(await pieces("/slow")).toEqual(PIECES);
      expect(await pieces("/gzip")).toEqual(PIECES);

      expect(
        await inside(`${HELPERS}
          const rows = [];
          for (const path of ["/broken", "/short", "/cut"]) {
            rows.push(await failure(get(path).then((r) => r.text())));
            const reader = (await get(path)).body.getReader();
            const { value } = await reader.read();
            rows.push(text(value).startsWith("first"), await failure(reader.read()));
          }
          return rows;`),
      ).toEqual(["/broken", "/short", "/cut"].flatMap(() => ["TypeError", true, "TypeError"]));

      expect(
        await inside(`${HELPERS}
          const early = new AbortController();
          const refused = failure(get("/silent", { signal: early.signal }));
          setTimeout(() => early.abort(), 50);
          const late = new AbortController();
          const response = await get("/stalled", { signal: late.signal });
          const reader = response.body.getReader();
          const first = text((await reader.read()).value);
          const next = failure(reader.read());
          late.abort();
          return [await refused, first, await next, response.bodyUsed];`),
      ).toEqual(["AbortError", "first", "AbortError", true]);
      await released("/silent");
      await released("/stalled");

      sent = 0;
      expect(
        await inside(`${HELPERS}
          globalThis.unread = await get("/huge");
          await new Promise((r) => setTimeout(r, 400));
          return [unread.status, unread.bodyUsed, await (await get("/small")).text()];`),
      ).toEqual([200, false, "small"]);
      const held = sent;
      expect(held).toBeLessThan(HUGE / 32);
      await inside(`await new Promise((r) => setTimeout(r, 200));`);
      expect(sent).toBe(held);
      await inside(`await unread.body.cancel();`);
      await released("/huge");

      await inside(`${HELPERS}
        globalThis.left = (await get("/stalled")).body.getReader();
        await left.read();`);
      expect(live.get("/stalled")!.size).toBe(1);
    } finally {
      if (place !== "app") await run("await __place.end()");
    }
    if (place === "app") await app.eval("setTimeout(() => location.reload()); 0");
    await released("/stalled");
    if (place === "app") await app.locator("#ready").waitFor();
  },
  60_000,
);

test("a piece of a body reaches the app before its next frame", async () => {
  const [turns, frames] = (await run(`${HELPERS}
    let turns = 0, frames = 0, counting = true;
    const count = () => { frames++; if (counting) requestAnimationFrame(count); };
    requestAnimationFrame(count);
    for await (const piece of (await get("/turns?t")).body) { turns += piece.length / 4; void get("/next?t"); }
    counting = false;
    return [turns, frames];`)) as [number, number];
  expect(turns).toBe(TURNS);
  expect(frames).toBeLessThan(TURNS * 0.75);
});

test("responses the app drops give their connections back", async () => {
  const answered = await run(`${HELPERS}
    let ok = 0;
    for (let i = 0; i < 40; i++) ok += (await get("/huge")).ok;
    return ok;`);
  expect(answered).toBe(40);
  expect(live.get("/huge")!.size).toBeLessThan(16);
});
