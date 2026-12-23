import { afterAll, afterEach, expect, test } from "bun:test";
import { dlopen, FFIType } from "bun:ffi";
import { connect, type Socket } from "node:net";
import { readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { launch, LINUX, REPO, type SkApp } from "../src/index";
import { readHandshake } from "../src/wire";

// Nothing pauses on Linux, where `debug` only says so.
if (LINUX) {
  const app = await launch({ app: "packages/test/fixtures/devtools-debugger/src/main.ts", label: "dt-debugger" });
  afterAll(() => app.close());
  test("without a debugger `debug` answers that it is unavailable", async () => {
    expect((await app.send("ping")).features).not.toContain("debug");
    await expect(app.send("debug", { op: "enable" })).rejects.toThrow();
  });
} else {
  const T = 40_000;
  const LOGIC = "src/logic.ts";
  const start = (label: string, env: Record<string, string> = {}) =>
    launch({ app: "packages/test/fixtures/devtools-debugger/src/main.ts", label, env: { SK_DEVTOOLS: "", ...env } });
  const app = await start("dt-debugger");
  afterAll(() => app.close());

  type Reply = { ok: boolean; data?: any; error?: string; paused?: number; pending?: boolean; unavailable?: boolean };

  /** One connection to the devtools, which answers by `id` and collects the events. */
  class Client {
    readonly events: any[] = [];
    #socket: Socket;
    #waiting = new Map<number, (reply: Reply) => void>();
    #last = 0;
    constructor(target: SkApp) {
      const { port, token } = readHandshake(target.slotDir);
      this.token = token;
      this.#socket = connect({ host: "127.0.0.1", port });
      this.#socket.on("error", () => {});
      const lines = createInterface({ input: this.#socket });
      // An app that ends resets the connection.
      lines.on("error", () => {});
      lines.on("line", (line) => {
        const message = JSON.parse(line);
        if (message.event) this.events.push(message);
        else this.#waiting.get(message.id)?.(message);
      });
    }
    private token: string;
    ask(cmd: string, args: Record<string, unknown> = {}): Promise<Reply> {
      const id = ++this.#last;
      const reply = new Promise<Reply>((resolve) => this.#waiting.set(id, resolve));
      this.#socket.write(`${JSON.stringify({ token: this.token, id, cmd, ...args })}\n`);
      return reply;
    }
    async debug(op: string, args: Record<string, unknown> = {}): Promise<any> {
      const reply = await this.ask("debug", { op, ...args });
      if (!reply.ok) throw new Error(`${op}: ${reply.error}`);
      return reply.data;
    }
    /** The next pause, or the one there is. */
    async pause(): Promise<any> {
      const { paused } = await this.debug("wait", { timeoutMs: 5000 });
      if (!paused) throw new Error("the app did not pause");
      return paused;
    }
    async event(type: string): Promise<any> {
      return until(`the event ${type}`, async () => this.events.find((e) => e.type === type));
    }
    close(): void {
      this.#socket.destroy();
    }
  }
  const clients: Client[] = [];
  const client = (target = app): Client => {
    const made = new Client(target);
    clients.push(made);
    return made;
  };
  afterEach(async () => {
    for (const each of clients.splice(0)) each.close();
    await ctl("debug", "detach");
    await until("the app to run", async () => !(await app.send("debug", { op: "status" })).paused);
    await app.eval("trail.length = 0");
  });

  async function until<R>(what: string, probe: () => Promise<R>): Promise<NonNullable<R>> {
    const end = Date.now() + 10_000;
    for (;;) {
      const value = await probe().catch(() => undefined);
      if (value) return value;
      if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
      await Bun.sleep(25);
    }
  }

  /** The state once the engine is let go of: a pause ends before the UI thread gets to that. */
  const detached = () =>
    until("the detach", async () => {
      const state = await app.send("debug", { op: "status" });
      return !state.attached && state;
    });

  const ctl = async (...args: string[]): Promise<Reply & { code: number; text: string }> => {
    const child = Bun.spawn(
      [process.execPath, join(REPO, "packages/cli/devtools/ctl.ts"), "--dist", app.slotDir, "--json", ...args],
      { stdout: "pipe", stderr: "pipe", windowsHide: true },
    );
    const [text, errors, code] = await Promise.all([
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
      child.exited,
    ]);
    if (!text.startsWith("{")) throw new Error(`ctl ${args.join(" ")}: ${text}${errors}`);
    return { ...JSON.parse(text), code, text };
  };

  /** The line of the code the app runs that has `text`. */
  const lineOf = async (text: string): Promise<number> => {
    const c = client();
    await c.debug("enable");
    const source = await c.debug("source", { url: LOGIC });
    await c.debug("detach");
    const line = (source.text as string).split("\n").findIndex((l) => l.includes(text));
    expect(line).toBeGreaterThanOrEqual(0);
    return line + 1;
  };
  const trail = (): Promise<string[]> => app.eval("trail.slice()");
  const click = (c: Client, selector: string, more = {}) => c.ask("click", { selector, ...more });
  const top = (stack: any): string => stack.frames[0].function;

  test(
    "a breakpoint in a click handler, from the command line",
    async () => {
      const line = await lineOf("add(order.count, 1)");
      const set = await ctl("debug", "break", `${LOGIC}:${line}`);
      expect(set.data.places).toHaveLength(1);
      expect(set.data.places[0].line).toBe(line);

      const clicked = await ctl("click", ".handle");
      expect([clicked.ok, clicked.pending, clicked.code]).toEqual([false, true, 0]);

      const waited = await ctl("debug", "wait");
      expect(waited.data.paused).toMatchObject({ reason: "breakpoint", breakpoint: set.data.breakpoint });
      const stack = await ctl("debug", "stack");
      expect(top(stack.data)).toBe("handle");
      expect(stack.data.frames.some((f: any) => f.place?.module?.endsWith("App.vue"))).toBe(true);

      const scopes = (await ctl("debug", "scopes")).data.scopes;
      const variables = scopes.filter((s: any) => s.local).flatMap((s: any) => s.variables ?? []);
      const value = (name: string) => variables.find((v: any) => v.name === name)?.value;
      expect(value("n")).toMatchObject({ type: "number", text: "3" });
      const order = await ctl("debug", "props", value("order").object);
      expect(order.data.properties.find((p: any) => p.name === "item").value.text).toBe("Pears");

      expect((await ctl("debug", "eval", "order.count + n")).data.result.text).toBe("6");
      expect((await ctl("eval", "order.item")).data.value).toBe("Pears");
      expect((await ctl("debug", "set", "order", "({ count: 100 })")).code).toBe(0);

      const into = await ctl("debug", "step", "into");
      expect(into.data.paused.function).toBe("add");
      const out = await ctl("debug", "step", "out");
      expect(out.data.paused.function).toBe("handle");
      await ctl("debug", "step");
      const over = await ctl("debug", "eval", "total");
      expect(Number(over.data.result.text)).toBeGreaterThanOrEqual(101);
      const target = await ctl("debug", "step", "to", String(line + 3));
      expect(target.data.paused.place.line).toBeGreaterThanOrEqual(line + 2);

      await ctl("debug", "resume");
      const finished = await until("the click", async () => (await ctl("debug")).data.finished);
      expect(finished).toMatchObject({ command: "click", reply: { ok: true } });
      expect(await trail()).toEqual(["handled 111"]);
    },
    T,
  );

  test(
    "conditions stop where they hold, logpoints print and never stop",
    async () => {
      const c = client();
      const line = await lineOf("round ${i}");
      const { next } = await app.logs();
      await c.debug("break", { url: LOGIC, line, log: '"at", i' });
      const other = await lineOf("handled ${total}");
      await c.debug("break", { url: LOGIC, line: other, condition: "n === 30" });
      expect((await click(c, ".repeat")).ok).toBe(true);
      expect((await click(c, ".handle")).ok).toBe(true);
      const printed = (await app.logs(next)).entries.filter((e) => e.text.startsWith("at "));
      expect(printed.map((e) => e.text)).toEqual(["at 0", "at 1", "at 2", "at 3", "at 4"]);

      await c.debug("unbreak");
      await c.debug("break", { url: LOGIC, line, condition: "i === 3" });
      await click(c, ".repeat");
      await c.pause();
      expect((await c.debug("eval", { expression: "i" })).result.text).toBe("3");
      await c.debug("resume");
      expect(await until("the loop", async () => (await trail()).filter((t) => t === "round 4").length === 2)).toBe(
        true,
      );
    },
    T,
  );

  test(
    "a step over an await lands behind it, and the stack names who waits",
    async () => {
      const c = client();
      const line = await lineOf("await soon(asked)");
      await c.debug("break", { url: LOGIC, line });
      await click(c, ".outer");
      const before = await c.pause();
      await c.debug("step");
      const after = await c.pause();
      expect(after.pause).toBeGreaterThan(before.pause);
      expect([after.function, after.reason]).toEqual(["load", "step"]);
      expect(after.place.line).toBeGreaterThan(line);
      const stack = await c.debug("stack");
      expect(stack.awaiting.map((f: any) => f.function)).toContain("outer");
      await c.debug("resume");
      await until("the end", async () => (await trail()).join() === "loaded 8,outer");
    },
    T,
  );

  test(
    "exceptions stop where they are thrown, caught ones only when asked for",
    async () => {
      const c = client();
      await c.debug("exceptions", { mode: "uncaught" });
      expect((await click(c, ".survive")).ok).toBe(true);
      await c.debug("exceptions", { mode: "all" });
      expect((await click(c, ".survive")).pending).toBe(true);
      const paused = await c.pause();
      expect(paused).toMatchObject({ reason: "exception", function: "fail" });
      expect(paused.exception.text).toBe("out of stock");
      await c.debug("resume");
      await until("the handler", async () => (await trail()).length === 2);
      await c.debug("exceptions", { mode: "none" });
      expect((await click(c, ".survive")).ok).toBe(true);
    },
    T,
  );

  test(
    "while paused the devtools answer, the rest is refused, and what comes late is an error",
    async () => {
      const c = client();
      await c.debug("break", { url: LOGIC, line: await lineOf("add(order.count, 1)") });
      await click(c, ".handle");
      const { pause } = await c.pause();
      for (const cmd of ["ping", "logs", "net", "issues", "sources", "perf"]) expect((await c.ask(cmd)).ok).toBe(true);
      const refused = await c.ask("query", { selector: "main" });
      expect([refused.ok, refused.unavailable, refused.paused]).toEqual([false, true, pause]);
      expect(refused.pending).toBeUndefined();

      const held = (await c.debug("eval", { expression: "order" })).result.object;
      await c.debug("step");
      const next = await c.pause();
      expect(next.pause).toBe(pause + 1);
      expect((await c.ask("debug", { op: "stack", pause })).ok).toBe(false);
      expect((await c.ask("debug", { op: "properties", object: held })).ok).toBe(false);
      expect((await c.ask("debug", { op: "resume", pause })).ok).toBe(false);
      expect((await c.debug("status")).paused.pause).toBe(next.pause);

      const endless = c.debug("eval", { expression: "(() => { for (;;) {} })()" }).catch((e) => e);
      await until("the stop", async () => (await c.debug("stop")).stopped);
      expect(await endless).toBeInstanceOf(Error);
      expect((await c.debug("eval", { expression: "n" })).result.text).toBe("3");
      await c.debug("resume");
      expect((await c.ask("debug", { op: "stack" })).ok).toBe(false);
    },
    T,
  );

  test(
    "no promise job and no timer runs during a pause",
    async () => {
      const c = client();
      await c.debug("break", { url: LOGIC, line: await lineOf('trail.push("queued")') });
      await app.eval("globalThis.ticks = 0; globalThis.ticking = setInterval(() => ticks++, 5); 0");
      await until("the interval", async () => (await app.eval("ticks")) > 2);
      await click(c, ".queue");
      await c.pause();
      const read = async (code: string) => (await c.debug("eval", { expression: code })).result.text;
      const ticks = await read("ticks");
      await Bun.sleep(400);
      expect(await read("ticks")).toBe(ticks);
      expect(await read("trail.length")).toBe("0");
      await c.debug("resume");
      await until("the timer", async () => (await trail()).length === 3);
      expect(await trail()).toEqual(["queued", "job", "timer"]);
      await app.eval("clearInterval(ticking)");
    },
    T,
  );

  test(
    "each session has its own breakpoints, and the app resumes after the last one",
    async () => {
      const [a, b] = [client(), client()];
      const line = await lineOf("add(order.count, 1)");
      await a.debug("break", { url: LOGIC, line });
      const named = await b.debug("break", { url: LOGIC, line: line + 1, session: "named" });
      expect((await a.ask("debug", { op: "unbreak", breakpoint: named.breakpoint })).ok).toBe(false);
      await click(a, ".handle");
      await b.pause();
      const left = await a.debug("detach");
      expect(left.breakpoints.map((x: any) => x.breakpoint)).toEqual([named.breakpoint]);
      expect((await b.debug("status")).paused).not.toBeNull();
      // `wait` made the connection of `b` a session as well.
      await b.debug("detach");
      expect((await b.debug("status")).paused).not.toBeNull();
      await b.debug("detach", { session: "named" });
      await until("the click", async () => (await trail()).length === 1);
      expect(await detached()).toMatchObject({ breakpoints: [] });
    },
    T,
  );

  test(
    "a step to a place the app never reaches ends with its session",
    async () => {
      const [a, b] = [client(), client()];
      const line = await lineOf("add(order.count, 1)");
      const caught = await lineOf('trail.push("survived")');
      const strand = async (): Promise<void> => {
        await a.debug("break", { url: LOGIC, line });
        await click(a, ".handle");
        await a.pause();
        await a.debug("step", { kind: "to", url: LOGIC, line: caught });
        await until("the click", async () => (await trail()).includes("handled 14"));
        await a.debug("detach");
      };
      await b.debug("enable");
      await strand();
      expect((await click(b, ".survive")).ok).toBe(true);

      await b.debug("detach");
      await strand();
      expect((await b.debug("status")).attached).toBe(false);
      const lines = [line, line + 1, line + 2];
      for (const each of lines) await b.debug("break", { url: LOGIC, line: each });
      await click(b, ".handle");
      for (const each of lines) {
        expect((await b.pause()).place.line).toBe(each);
        await b.debug("resume");
      }
    },
    T,
  );

  test(
    "script that hangs in the debugger ends with the last session",
    async () => {
      const endless = "(() => { for (;;) {} })()";
      const evaluates = client();
      await evaluates.debug("break", { url: LOGIC, line: await lineOf("add(order.count, 1)") });
      await click(evaluates, ".handle");
      await evaluates.pause();
      void evaluates.debug("eval", { expression: endless });
      await Bun.sleep(200);
      evaluates.close();
      await until("the click", async () => (await trail()).length === 1);

      // Its connection stays, but its lease runs out.
      const waits = client();
      const at = { url: LOGIC, line: await lineOf("round ${i}") };
      await waits.debug("break", { ...at, condition: endless, session: "leased", leaseMs: 1000 });
      void click(waits, ".repeat");
      await until("the loop", async () => (await trail()).length === 6);
      expect(await detached()).toMatchObject({ breakpoints: [] });
    },
    T,
  );

  test(
    "a client that is gone takes its breakpoints along and the app goes on",
    async () => {
      const c = client();
      await c.debug("break", { url: LOGIC, line: await lineOf("add(order.count, 1)") });
      await click(c, ".handle");
      await c.pause();
      c.close();
      await until("the click", async () => (await trail()).length === 1);
      const left = await detached();
      expect([left.breakpoints, left.finished]).toEqual([[], undefined]);
    },
    T,
  );

  test(
    "the devtools alone do not slow the app down, nor does a session that is over",
    async () => {
      const c = client();
      const cost = async (code: string) => {
        const times: number[] = [];
        for (let i = 0; i < 5; i++) {
          await app.eval(`took = undefined; (async () => { const from = performance.now();
            ${code}; took = performance.now() - from; })(); 0`);
          times.push(await until("the measurement", () => app.eval("took")));
        }
        return Math.min(...times);
      };
      const awaits = "const f = async (i) => i; for (let i = 0; i < 1e5; i++) await f(i)";
      const calls = "const f = (o, n) => o.v + n; let n = 0; for (let i = 0; i < 1e7; i++) n = f({ v: 1 }, n) | 0";
      await app.eval("var took");
      const before = [await cost(awaits), await cost(calls)] as const;
      await c.ask("subscribe", { sub: ["debug", "logs", "tree", "net", "issues"] });
      expect((await c.debug("status")).attached).toBe(false);
      expect((await c.debug("enable")).attached).toBe(true);
      expect((await c.debug("detach")).attached).toBe(false);
      // Attached, the awaits take 5 times as long and the calls 50 times.
      expect(await cost(awaits)).toBeLessThan(before[0] * 3);
      expect(await cost(calls)).toBeLessThan(before[1] * 10);
    },
    T,
  );

  test(
    "a subscription hears of the pause and of the result it held up",
    async () => {
      const c = client();
      const line = await lineOf("add(order.count, 1)");
      expect((await c.ask("ping")).data.features).toContain("debug");
      await c.ask("subscribe", { sub: ["debug"] });
      expect((await c.event("state")).paused).toBeNull();
      await c.debug("break", { url: LOGIC, line });
      await click(c, ".handle");
      const paused = await c.event("paused");
      expect(paused).toMatchObject({ event: "debug", context: "main", place: { line } });
      const late = client();
      await late.ask("subscribe", { sub: ["debug"] });
      expect((await late.event("state")).paused.pause).toBe(paused.pause);
      await c.debug("resume");
      expect((await c.event("resumed")).pause).toBe(paused.pause);
      expect(await c.event("finished")).toMatchObject({ pause: paused.pause, command: "click", reply: { ok: true } });
    },
    T,
  );

  test(
    "a click in a second window stops both, and both work afterwards",
    async () => {
      const c = client();
      await click(c, ".open");
      const window = await until("the second window", async () => {
        const { windows } = await app.send("windows");
        return windows.length === 2 && windows[1].id;
      });
      const line = await lineOf("add(order.count, 1)");
      await c.debug("break", { url: LOGIC, line });
      expect((await click(c, ".inside", { window })).pending).toBe(true);
      await c.pause();
      expect((await c.ask("query", { selector: ".handle" })).ok).toBe(false);
      await c.debug("resume");
      await until("the click", async () => (await trail()).join() === "handled 41");
      await c.debug("unbreak");
      expect((await click(c, ".inside", { window })).ok).toBe(true);
      expect((await click(c, ".handle")).ok).toBe(true);
      expect(await trail()).toEqual(["handled 41", "handled 41", "handled 14"]);
    },
    T,
  );

  test(
    "location.reload() ends the pause, and the breakpoint waits in the new page",
    async () => {
      const c = client();
      const line = await lineOf("add(order.count, 1)");
      await c.debug("break", { url: LOGIC, line });
      const next = await c.debug("break", { url: LOGIC, line: line + 1 });
      await click(c, ".handle");
      const first = await c.pause();
      await app.eval("globalThis.old = true");
      await c.debug("eval", { expression: "location.reload()" });
      await until("the new page", async () => await app.eval("globalThis.old === undefined && !!globalThis.trail"));
      await until("the button", async () => (await app.query(".handle")).count === 1);
      await c.debug("unbreak", { breakpoint: next.breakpoint });
      await click(c, ".handle");
      const second = await c.pause();
      expect(second.place.line).toBe(line);
      expect(second.place.module).toBe(first.place.module);
      expect(second.pause).toBeGreaterThan(first.pause);
      await c.debug("resume");
      await until("the click", async () => (await trail()).length === 1);
    },
    T,
  );

  test(
    "turned off during a pause, the devtools let the app go on",
    async () => {
      const own = await start("dt-debugger-off");
      try {
        const c = client(own);
        await c.debug("enable");
        await c.debug("break", { url: LOGIC, line: await lineOf("add(order.count, 1)") });
        await click(c, ".handle");
        await c.pause();
        const { port } = readHandshake(own.slotDir);
        const again = "setTimeout(() => __sk_appDevtools.enable(), 100); __sk_appDevtools.disable()";
        void c.ask("debug", { op: "eval", expression: again });
        // Only an app that runs has timers.
        await until("the new port", async () => readHandshake(own.slotDir).port !== port);
        const fresh = client(own);
        expect(await fresh.debug("status")).toMatchObject({ paused: null, breakpoints: [] });
        expect((await fresh.ask("eval", { js: "trail.length" })).data.value).toBe(1);
      } finally {
        await own.close();
      }
    },
    T,
  );

  test(
    "an app that closes itself during a pause ends as it always does",
    async () => {
      // The host names the quit hooks that ran, and this adds one.
      const hook = "SK_SHUTDOWN_DELAY_MS";
      const own = await start("dt-debugger-quit", { [hook]: "1" });
      try {
        const c = client(own);
        const line = await lineOf("add(order.count, 1)");
        await c.debug("break", { url: LOGIC, line });
        await c.debug("break", { url: LOGIC, line: line + 1 });
        await click(c, ".handle");
        await c.pause();
        void c.debug("eval", { expression: "__SK_WINDOW__.appWindow.close()" });
        await until("the end of the app", async () => own.child.exitCode !== null);
        expect(own.child.exitCode).toBe(0);
        expect(readFileSync(own.hostLog, "utf8")).toContain(hook);
      } finally {
        await own.close();
      }
    },
    T,
  );

  if (process.platform === "win32") {
    const WM_CLOSE = 0x0010;
    const user32 = dlopen("user32.dll", {
      PostMessageW: { args: [FFIType.u64, FFIType.u32, FFIType.u64, FFIType.i64], returns: FFIType.i32 },
      FindWindowW: { args: [FFIType.ptr, FFIType.ptr], returns: FFIType.u64 },
    });
    afterAll(() => user32.close());

    test(
      "nothing stops while a second window that was closed in a pause goes",
      async () => {
        const own = await start("dt-debugger-second");
        try {
          const c = client(own);
          await click(c, ".open");
          const window = await until("the second window", async () => {
            const { windows } = await own.send("windows");
            return windows.length === 2 && windows[1].id;
          });
          const path = join(tmpdir(), `sk-second-${process.pid}.png`);
          const { hwnd } = await own.send("screenshot", { window, path, backend: "render_to_image" });
          rmSync(path, { force: true });
          await c.debug("break", { url: LOGIC, line: await lineOf('trail.push("closed")') });
          await c.debug("break", { url: LOGIC, line: await lineOf("add(order.count, 1)") });
          await click(c, ".handle");
          await c.pause();
          user32.symbols.PostMessageW(BigInt(hwnd), WM_CLOSE, 0n, 0n);
          await until("the close", async () => (await own.eval("trail.join()")) === "handled 14,closed");
          expect((await click(c, ".handle")).pending).toBe(true);
          await c.pause();
        } finally {
          await own.close();
        }
      },
      T,
    );

    test(
      "closing the window during a pause ends the app",
      async () => {
        const own = await start("dt-debugger-close");
        try {
          const hwnd = await own.hwnd();
          const c = client(own);
          await c.debug("break", { url: LOGIC, line: await lineOf("add(order.count, 1)") });
          await click(c, ".handle");
          await c.pause();
          user32.symbols.PostMessageW(hwnd, WM_CLOSE, 0n, 0n);
          await until("the end of the app", async () => own.child.exitCode !== null);
          expect(own.child.exitCode).toBe(0);
        } finally {
          await own.close();
        }
      },
      T,
    );

    test(
      "a quit from the tray during a pause ends the app",
      async () => {
        const own = await start("dt-debugger-tray");
        try {
          await own.eval("__sk_appTray.set({ tooltip: 'Fixture', menu: [] })");
          const name = Buffer.from(`Skathi.Tray.${own.pid}.1\0`, "utf16le");
          const tray = await until("the tray", async () => user32.symbols.FindWindowW(name, null));
          const c = client(own);
          await c.debug("break", { url: LOGIC, line: await lineOf("add(order.count, 1)") });
          await click(c, ".handle");
          await c.pause();
          const WM_ENDSESSION = 0x0016;
          user32.symbols.PostMessageW(tray, WM_ENDSESSION, 1n, 0n);
          await until("the end of the app", async () => own.child.exitCode !== null);
          expect(own.child.exitCode).toBe(0);
        } finally {
          await own.close();
        }
      },
      T,
    );
  }
}
