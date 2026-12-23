// The debugger in workers and isolates: each pauses on its own thread, and the window goes on.

import { afterAll, afterEach, describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { launch, LINUX, REPO, type SkApp } from "../src/index";
import { Client } from "./_debug-client";
import { until } from "./_edited-app";

const T = 40_000;
const FIXTURE = "packages/test/fixtures/devtools-debug-workers/src";

// Nothing pauses on Linux.
describe.skipIf(LINUX)("workers and isolates in the debugger", async () => {
  if (LINUX) return;
  const start = (label: string) => launch({ app: `${FIXTURE}/main.ts`, label, env: { SK_DEVTOOLS: "" } });
  const app = await start("dt-debug-workers");
  afterAll(() => app.close());

  const clients: Client[] = [];
  const sessions: string[] = [];
  const client = (target = app): Client => {
    const made = new Client(target);
    clients.push(made);
    return made;
  };
  const line = (file: string, text: string): number => {
    const lines = readFileSync(join(REPO, FIXTURE, file), "utf8").split("\n");
    const at = lines.findIndex((each) => each.includes(text));
    expect(at).toBeGreaterThanOrEqual(0);
    return at + 1;
  };
  const contexts = async (c: Client): Promise<any[]> => (await c.debug("status")).contexts;
  const heard = (target = app): Promise<string[]> => target.eval("heard.slice()");
  const hears = (text: string, target = app) => until(`"${text}"`, async () => (await heard(target)).includes(text));

  /** A running worker of the fixture and the name of its context. */
  const worker = async (c: Client, target = app): Promise<string> => {
    const before = (await contexts(c)).map((each) => each.context);
    await target.eval('heard.length = 0; globalThis.worker = start("areas"); 0');
    await hears("ready", target);
    const now = (await contexts(c)).find((each) => !before.includes(each.context));
    expect(now).toMatchObject({ label: "areas" });
    return now.context;
  };
  const pausedIn = async (c: Client, context: string): Promise<any> => {
    const state = await c.debug("wait", { context, timeoutMs: 5000 });
    if (!state.paused) throw new Error(`${context} did not pause`);
    return state;
  };
  /** An isolate and the name of its context. */
  const isolate = async (options: object, target = app): Promise<string> => {
    await target.eval(`globalThis.isolate = undefined; globalThis.result = undefined;
      isolation.isolator.create(${JSON.stringify(options)}).then((made) => {
        globalThis.isolate = made;
        made.exited.then(({ reason }) => { globalThis.ended = reason; });
      }, (error) => { globalThis.isolate = { id: String(error) }; }); globalThis.ended = undefined; 0`);
    return `isolate:${await until("the isolate", () => target.eval("isolate?.id"))}`;
  };
  const evaluate = (code: string, target = app) =>
    target.eval(`isolate.evaluate(${JSON.stringify(`${code}\n//# sourceURL=guest.js`)}).then(
      (value) => { globalThis.result = String(value); }, (error) => { globalThis.result = String(error); }); 0`);

  afterEach(async () => {
    for (const each of clients.splice(0)) each.close();
    for (const session of sessions.splice(0)) await app.send("debug", { op: "detach", session });
    await app.eval("globalThis.worker?.terminate(); globalThis.isolate?.terminate?.(); 0");
    await until("the contexts to end", async () => (await app.send("debug", { op: "status" })).contexts.length === 1);
  });

  test(
    "a breakpoint in a file stops every context that loads it, each on its own",
    async () => {
      const c = client();
      const name = await worker(c);
      const at = line("area.ts", "size.width * size.height");
      const set = await c.debug("break", { url: "src/area.ts", line: at });
      await until("both places", async () => {
        const { breakpoints } = await c.debug("status");
        return breakpoints[0].places.length === 2;
      });
      const { places } = (await c.debug("status")).breakpoints[0];
      expect(places.map((place: any) => [place.context, place.line])).toEqual([
        [undefined, at],
        [name, at],
      ]);
      expect(set.breakpoint).toBeGreaterThan(0);

      await app.eval("worker.postMessage({ width: 4 }); 0");
      const state = await c.debug("wait", { timeoutMs: 5000 });
      expect(state).toMatchObject({ context: name, paused: { reason: "breakpoint", function: "area" } });
      expect(state.paused.place.file).toEndWith(`${FIXTURE}/area.ts`);

      // The window goes on, and stops at the same line by itself.
      expect(await app.eval("[1, 2].length")).toBe(2);
      const asked = c.ask("eval", { js: "area(2, 3)" });
      await until("the window to pause", async () => (await c.debug("status")).paused);
      const paused = (await contexts(c)).filter((each) => each.paused).map((each) => each.context);
      expect(paused).toEqual(["main", name]);
      const read = async (context: string) =>
        (await c.debug("eval", { context, expression: "size.width" })).result.text;
      expect([await read("main"), await read(name)]).toEqual(["2", "4"]);
      await c.debug("resume");
      expect((await asked).pending).toBe(true);
      expect(await app.eval("1 + 1")).toBe(2);

      const stack = await c.debug("stack", { context: name });
      expect(stack.frames[0].function).toBe("area");
      expect(stack.frames[1].place).toMatchObject({ line: line("area.worker.ts", "area(task.width, 10)") });
      const { scopes } = await c.debug("scopes", { context: name });
      const variables = scopes.flatMap((scope: any) => scope.variables ?? []).map((each: any) => each.name);
      expect(variables).toContain("size");
      await c.debug("set", { context: name, name: "width", expression: "5" });
      await c.debug("eval", { context: name, expression: "size.width = 6" });

      await c.debug("step", { context: name });
      const next = await until("the step", async () => (await c.debug("status", { context: name })).paused);
      expect(next).toMatchObject({ reason: "step", place: { line: at + 1 } });
      // The console of the worker reads the frame, too.
      expect((await c.ask("eval", { source: name, js: "result" })).data.value).toBe(60);
      await c.debug("resume", { context: name });
      await hears("area 60, task 1");
    },
    T,
  );

  test(
    "sk ctl follows a pause into its worker",
    async () => {
      const ctl = async (...args: string[]): Promise<any> => {
        const cli = [process.execPath, join(REPO, "packages/cli/devtools/ctl.ts"), "--dist", app.slotDir, "--json"];
        const child = Bun.spawn([...cli, ...args], { stdout: "pipe", stderr: "pipe" });
        const [out, error] = [await new Response(child.stdout).text(), await new Response(child.stderr).text()];
        if ((await child.exited) !== 0) throw new Error(error || out);
        return JSON.parse(out).data;
      };
      const name = await worker(client());
      sessions.push("ctl");
      await ctl("debug", "break", `src/area.ts:${line("area.ts", "size.width * size.height")}`);
      await app.eval("worker.postMessage({ width: 4 }); 0");
      expect(await ctl("debug", "wait")).toMatchObject({ context: name, paused: { function: "area" } });
      expect((await ctl("eval", "size.width", "--source", name)).value).toBe(4);
      const end = line("area.ts", "return result");
      const next = await ctl("debug", "step", "to", String(end), "--context", name);
      expect(next).toMatchObject({ context: name, paused: { function: "area", place: { line: end } } });
      await ctl("debug", "detach");
      sessions.pop();
      await hears("area 40, task 1");
    },
    T,
  );

  test(
    "a worker stops in its first lines, at an exception and on request",
    async () => {
      const c = client();
      await c.debug("break", { url: "area.worker.ts", line: line("area.worker.ts", "let done = 0") });
      await app.eval('heard.length = 0; globalThis.worker = start("early"); 0');
      const first = await c.debug("wait", { timeoutMs: 5000 });
      expect(first.paused.place.line).toBe(line("area.worker.ts", "let done = 0"));
      const context = first.context;
      expect(await heard()).toEqual([]);
      await c.debug("resume", { context });
      await hears("ready");

      await c.debug("exceptions", { mode: "all" });
      await app.eval("worker.postMessage({ fail: true }); 0");
      const thrown = await pausedIn(c, context);
      expect(thrown.paused).toMatchObject({ reason: "exception", exception: { text: "no such task" } });
      await c.debug("exceptions", { context, mode: "none" });
      await c.debug("resume", { context });

      await app.eval("worker.postMessage({ spin: true }); 0");
      await Bun.sleep(100);
      await c.debug("pause", { context });
      const asked = await pausedIn(c, context);
      expect(asked.paused).toMatchObject({ reason: "pause" });
      await c.debug("eval", { context, expression: "task.spin = false" });
      await c.debug("resume", { context });
      await app.eval("worker.postMessage({ width: 1 }); 0");
      await hears("area 10, task 1");
    },
    T,
  );

  test(
    "terminate() ends a paused worker, also one that evaluates",
    async () => {
      const c = client();
      await c.ask("subscribe", { sub: ["debug"] });
      await c.debug("break", { url: "src/area.ts", line: line("area.ts", "const size") });
      for (const busy of [false, true]) {
        const name = await worker(c);
        await app.eval("worker.postMessage({ width: 4 }); 0");
        await pausedIn(c, name);
        const lost = busy && c.ask("debug", { op: "eval", context: name, expression: "for (;;);" });
        if (busy) await Bun.sleep(100);
        await app.eval("worker.terminate(); 0");
        await until("the worker to end", async () => (await contexts(c)).length === 1);
        if (lost) expect((await lost).ok).toBe(false);
        const gone = await c.ask("debug", { op: "stack", context: name });
        expect(gone).toMatchObject({ ok: false, unavailable: true });
        expect(await app.eval("1 + 1")).toBe(2);
      }
      // The first worker began and ended, and so did the second.
      const told = () => c.events.filter((each) => each.type === "contexts").map(({ contexts }) => contexts.length);
      await until("the last event", async () => told().length === 4);
      expect(told()).toEqual([2, 1, 2, 1]);
    },
    T,
  );

  test(
    "a session that ends lets its worker go on, and nothing stays attached",
    async () => {
      const watching = client();
      const name = await worker(watching);
      expect((await watching.debug("status", { context: name })).attached).toBe(false);
      const c = client();
      await c.debug("break", { url: "src/area.ts", line: line("area.ts", "const size") });
      await app.eval("worker.postMessage({ width: 7 }); 0");
      await pausedIn(c, name);
      c.close();
      await hears("area 70, task 1");
      await until("the detach", async () => {
        const each = async (context: string) => (await watching.debug("status", { context })).attached;
        return !(await each(name)) && !(await each("main"));
      });
    },
    T,
  );

  test(
    "a worker stuck in the debugger goes on when the last session ends, and takes nothing up after that",
    async () => {
      const endless = "(() => { for (;;) {} })()";
      const at = line("area.ts", "const size");
      const evaluates = client();
      let name = await worker(evaluates);
      await evaluates.debug("break", { url: "src/area.ts", line: at });
      await app.eval("worker.postMessage({ width: 4 }); 0");
      await pausedIn(evaluates, name);
      void evaluates.debug("eval", { context: name, expression: endless });
      await Bun.sleep(200);
      evaluates.close();
      await hears("area 40, task 1");
      await app.eval("worker.terminate(); 0");

      // The window ends the session of a worker that is stuck in a condition, with a command in its queue.
      const c = client();
      name = await worker(c);
      await c.debug("break", { url: "src/area.ts", line: at, condition: endless });
      await app.eval("worker.postMessage({ width: 5 }); 0");
      await Bun.sleep(200);
      const late = c.ask("debug", { op: "break", context: name, url: "src/area.ts", line: at });
      await c.debug("detach");
      expect((await late).ok).toBe(false);
      await hears("area 50, task 1");
      await app.eval("worker.postMessage({ width: 6 }); 0");
      await hears("area 60, task 2");
      expect(await c.debug("status", { context: name })).toMatchObject({ attached: false, breakpoints: [] });
    },
    T,
  );

  test(
    "an isolate with its own VM pauses without its time passing, and terminate() ends it",
    async () => {
      const c = client();
      const name = await isolate({ level: "vm", name: "guest", limits: { taskTime: 400 } });
      await c.debug("enable");
      await evaluate("(() => { let n = 2; debugger; n *= 21; return n; })()");
      const state = await c.debug("wait", { timeoutMs: 5000 });
      expect(state).toMatchObject({ context: name, paused: { reason: "debugger-statement" } });
      expect(state.contexts.at(-1)).toMatchObject({ context: name, label: "guest" });
      await Bun.sleep(1200);
      expect((await c.debug("eval", { context: name, expression: "n + 1" })).result.text).toBe("3");
      expect((await c.ask("eval", { source: name, js: "n" })).data.value).toBe(2);
      expect(await app.eval("1 + 1")).toBe(2);
      await c.debug("resume", { context: name });
      expect(await until("the result", () => app.eval("result"))).toBe("42");

      await evaluate("debugger; 1");
      await pausedIn(c, name);
      await app.eval("isolate.terminate(); 0");
      expect(await until("the end", () => app.eval("ended"))).toBe("terminated");

      // The limit still holds for script that runs.
      await isolate({ level: "vm", limits: { taskTime: 400 } });
      await evaluate("for (;;);");
      expect(await until("the end", () => app.eval("ended"))).toBe("timeout");
    },
    T,
  );

  test(
    "an isolate of the window's VM pauses with the window, one in another process says why it cannot",
    async () => {
      const c = client();
      const shared = await isolate({ level: "realm" });
      await expect(c.debug("pause", { context: shared })).rejects.toThrow("main");
      await c.debug("enable");
      await evaluate("(() => { let n = 5; debugger; return n; })()");
      const state = await c.debug("wait", { timeoutMs: 5000 });
      expect(state).toMatchObject({ context: "main", paused: { reason: "debugger-statement" } });
      expect((await c.debug("eval", { expression: "n" })).result.text).toBe("5");
      await Bun.sleep(1200);
      await c.debug("resume");
      expect(await until("the result", () => app.eval("result"))).toBe("5");
      await app.eval("isolate.terminate(); 0");

      if (!(await app.eval('isolation.isolator.supports("process").available'))) return;
      const apart = await isolate({ level: "process" });
      const known = (await contexts(c)).find((each) => each.context === apart);
      expect(known.unavailable).toBeString();
      expect(await c.ask("debug", { op: "pause", context: apart })).toMatchObject({ ok: false, unavailable: true });
    },
    T,
  );

  test(
    "an app closes with a worker and an isolate paused",
    async () => {
      const own: SkApp = await start("dt-debug-workers-close");
      try {
        const c = client(own);
        const name = await worker(c, own);
        const guest = await isolate({ level: "vm" }, own);
        await c.debug("break", { url: "src/area.ts", line: line("area.ts", "const size") });
        await own.eval("worker.postMessage({ width: 4 }); 0");
        await evaluate("debugger; 1", own);
        await pausedIn(c, name);
        await pausedIn(c, guest);
        await own.eval("setTimeout(() => window.close(), 10); 0");
        await until("the end of the app", async () => own.child.exitCode !== null);
        expect(own.child.exitCode).toBe(0);
      } finally {
        await own.close();
      }
    },
    T,
  );
});
