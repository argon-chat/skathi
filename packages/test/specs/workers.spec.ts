import { afterAll, expect, test } from "bun:test";
import { launch, needs } from "../src/index";

const WEBGPU = await needs("webgpu");

const app = await launch({
  app: "packages/test/fixtures/workers/src/main.ts",
  window: [360, 200],
  label: "workers",
});
afterAll(() => app.close());

const T = 60_000;

async function inPage(body: string): Promise<unknown> {
  await app.eval(
    `globalThis.__wk = undefined; (async () => { ${body} })().then(` +
      `v => { globalThis.__wk = JSON.stringify({ ok: v }); }, ` +
      `e => { globalThis.__wk = JSON.stringify({ err: (e && e.name) + ': ' + (e && e.message) }); }); 'started'`,
  );
  const until = Date.now() + 20_000;
  while (Date.now() < until) {
    const raw = await app.eval("globalThis.__wk === undefined ? '' : globalThis.__wk");
    if (raw) return JSON.parse(String(raw));
    await Bun.sleep(50);
  }
  throw new Error("the page body never settled");
}

/** A worker from source text, and a promise of its next message. */
const HELPERS = `
  const start = (source, options) => new Worker(URL.createObjectURL(new Blob([source], { type: "text/javascript" })), options);
  const next = (target) => new Promise((resolve, reject) => {
    target.onmessage = (event) => resolve(event.data);
    target.onerror = (event) => reject(new Error(event.message || "the worker failed"));
  });
`;

test(
  "workers built from TypeScript answer: a classic one, a module one with a top-level await, and a ?worker import",
  async () => {
    const got = await inPage(`
      const fixture = globalThis.__SK_TEST_WORKERS__;
      for (let i = 0; i < 300 && !fixture.done && !fixture.error; i++) await new Promise((r) => setTimeout(r, 50));
      const { classic, module, imported } = fixture.results;
      return {
        error: fixture.error,
        classic,
        module: module && { ...module, url: /^app:.*\\.js$/.test(module.url) },
        imported,
      };
    `);
    const echo = { values: [1, 2, 3], tag: "structured", nested: { list: [1, 2, 3] } };
    expect(got).toEqual({
      ok: {
        error: null,
        classic: { from: "classic", echo, sum: 6 },
        module: { from: "module", echo, sum: 106, offset: 100, url: true },
        imported: { from: "imported", echo, sum: 12, name: "imported" },
      },
    });
  },
  T,
);

test(
  "a worker has a worker's global, not a window's",
  async () => {
    const got = await inPage(`${HELPERS}
      const worker = start(\`postMessage({
        window: typeof window, document: typeof document, self: self === globalThis,
        fetch: typeof fetch, timers: typeof setTimeout, storage: typeof localStorage,
        cores: navigator.hardwareConcurrency > 0, name: self.name,
        gpu: typeof navigator.gpu, canvasContext: typeof GPUCanvasContext,
      })\`, { name: "probe" });
      const seen = await next(worker);
      worker.terminate();
      return seen;
    `);
    expect(got).toEqual({
      ok: {
        window: "undefined",
        document: "undefined",
        self: true,
        fetch: "function",
        timers: "function",
        storage: "undefined",
        cores: true,
        name: "probe",
        gpu: WEBGPU ? "object" : "undefined",
        canvasContext: "undefined",
      },
    });
  },
  T,
);

test(
  "a transferred buffer leaves the page, and a transferred port carries on in the worker",
  async () => {
    const got = await inPage(`${HELPERS}
      const worker = start(\`onmessage = (event) => {
        const { bytes, port } = event.data;
        const view = new Uint8Array(bytes);
        port.onmessage = (asked) => port.postMessage({ asked: asked.data, sum: view.reduce((a, b) => a + b, 0) });
        postMessage({ length: view.length, ports: event.ports.length }, []);
      }\`);
      const bytes = new Uint8Array(1 << 20).fill(3).buffer;
      const channel = new MessageChannel();
      const ready = next(worker);
      worker.postMessage({ bytes, port: channel.port2 }, [bytes, channel.port2]);
      const first = await ready;
      const answer = next(channel.port1);
      channel.port1.postMessage("sum?");
      const second = await answer;
      worker.terminate();
      return { left: bytes.byteLength, first, second };
    `);
    expect(got).toEqual({
      ok: { left: 0, first: { length: 1 << 20, ports: 1 }, second: { asked: "sum?", sum: 3 << 20 } },
    });
  },
  T,
);

test(
  "terminate() stops a worker that never yields, and the page stays live",
  async () => {
    const got = await inPage(`${HELPERS}
      const worker = start("postMessage('spinning'); for (;;) {}");
      const said = await next(worker);
      let late = 0;
      worker.onmessage = () => late++;
      worker.terminate();
      const again = start("onmessage = (event) => postMessage(event.data * 2)");
      const answer = next(again);
      again.postMessage(21);
      const doubled = await answer;
      again.terminate();
      return { said, doubled, late };
    `);
    expect(got).toEqual({ ok: { said: "spinning", doubled: 42, late: 0 } });
  },
  T,
);

test(
  "an error a worker does not handle reaches its Worker object",
  async () => {
    const got = await inPage(`${HELPERS}
      const worker = start("onmessage = () => { throw new RangeError('out of range'); }");
      const failed = new Promise((resolve) => {
        worker.onerror = (event) => { event.preventDefault(); resolve({ message: event.message, line: event.lineno > 0 }); };
      });
      worker.postMessage(1);
      const seen = await failed;
      worker.terminate();
      return { message: /RangeError: out of range/.test(seen.message), line: seen.line };
    `);
    expect(got).toEqual({ ok: { message: true, line: true } });
  },
  T,
);
