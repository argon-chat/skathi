import { afterAll, expect, test } from "bun:test";
import { launch } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/workers-std/src/main.ts",
  window: [360, 200],
  label: "workers-std",
});
afterAll(() => app.close());

const T = 60_000;

async function inPage(body: string): Promise<unknown> {
  await app.eval(
    `globalThis.__wks = undefined; (async () => { ${body} })().then(` +
      `v => { globalThis.__wks = JSON.stringify({ ok: v }); }, ` +
      `e => { globalThis.__wks = JSON.stringify({ err: (e && e.name) + ': ' + (e && e.message) }); }); 'started'`,
  );
  const until = Date.now() + 20_000;
  while (Date.now() < until) {
    const raw = await app.eval("globalThis.__wks === undefined ? '' : globalThis.__wks");
    if (raw) return JSON.parse(String(raw));
    await Bun.sleep(50);
  }
  throw new Error("the page body never settled");
}

test(
  "a worker imports the std modules a worker has, and a .toml file",
  async () => {
    const got = await inPage(`
      const fixture = globalThis.__SK_TEST_WORKERS_STD__;
      for (let i = 0; i < 300 && !fixture.report && !fixture.error; i++) await new Promise((r) => setTimeout(r, 50));
      return { error: fixture.error, report: fixture.report };
    `);
    expect(got).toEqual({
      ok: {
        error: null,
        report: {
          binary: 0xcbf43926,
          collections: 2,
          encoding: "AQID",
          intrinsics: 15,
          memory: 4,
          numeric: 255,
          os: true,
          runtime: true,
          gc: true,
          text: [1],
          time: 2000,
          toml: 7,
          units: 1.5,
          settings: "from a worker",
        },
      },
    });
  },
  T,
);

test(
  "a module a worker does not have throws NotSupportedError when touched, and the worker carries on",
  async () => {
    const got = await inPage(`
      const source = \`
        const outcome = (f) => { try { f(); return "ok"; } catch (e) { return e && e.name; } };
        postMessage({
          app: outcome(() => __sk_std.app),
          serial: outcome(() => __sk_std.serial),
          runtime: typeof __sk_std.runtime,
        });
      \`;
      const worker = new Worker(URL.createObjectURL(new Blob([source], { type: "text/javascript" })));
      const seen = await new Promise((resolve, reject) => {
        worker.onmessage = (event) => resolve(event.data);
        worker.onerror = (event) => reject(new Error(event.message || "the worker failed"));
      });
      worker.terminate();
      return seen;
    `);
    expect(got).toEqual({ ok: { app: "NotSupportedError", serial: "NotSupportedError", runtime: "object" } });
  },
  T,
);

test(
  "gc in a worker collects and measures the worker's own heap",
  async () => {
    const got = await inPage(`
      globalThis.__held = Array.from({ length: 300000 }, (_, i) => ({ i }));
      const { gc } = __sk_std;
      gc.collect({ release: false });
      const page = gc.stats().objects;
      const source = \`
        const before = __sk_std.gc.stats().collections.full.count;
        __sk_std.gc.collect({ release: false });
        const after = __sk_std.gc.stats();
        postMessage({ objects: after.objects, collected: after.collections.full.count > before });
      \`;
      const worker = new Worker(URL.createObjectURL(new Blob([source], { type: "text/javascript" })));
      const seen = await new Promise((resolve, reject) => {
        worker.onmessage = (event) => resolve(event.data);
        worker.onerror = (event) => reject(new Error(event.message || "the worker failed"));
      });
      worker.terminate();
      delete globalThis.__held;
      return { collected: seen.collected, own: seen.objects < page / 2 };
    `);
    expect(got).toEqual({ ok: { collected: true, own: true } });
  },
  T,
);
