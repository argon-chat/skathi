import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { EXE_SUFFIX, launch, packagedSlot, REPO, TARGET, WINDOWS, type SkApp } from "../src/index";
import { Client } from "./_debug-client";
import { until } from "./_edited-app";
import { controls } from "./_native-inspector";

const EXE = join(REPO, "target", TARGET, "debug", "examples", `embed${EXE_SUFFIX}`);
const PAYLOAD = join(REPO, "packages", "test", "fixtures", "embed", "dist", "debug", ".sk", "app.skpk");

function run(cmd: string, args: string[], timeout: number) {
  const r = spawnSync(cmd, args, { cwd: REPO, encoding: "utf8", timeout, windowsHide: true });
  if (r.status !== 0) throw new Error(`${cmd} ${args.join(" ")} failed (${r.status ?? r.signal}):\n${r.stderr}`);
  return r;
}

// macOS: AppKit refuses the example's app off the main thread; Linux: the example does not find its payload.
test.skipIf(!WINDOWS)(
  "an embedded app calls its native module's functions and tasks, hears its events, and closes without ending the process",
  () => {
    run("cargo", ["build", "-p", "sk-app", "--target", TARGET, "--example", "embed", "--features", "prod"], 900_000);
    run("bun", ["packages/cli/cli/sk.ts", "build", "packages/test/fixtures/embed", "--payload-only"], 120_000);
    expect(existsSync(EXE)).toBe(true);

    const r = spawnSync(EXE, [PAYLOAD, "--self-test"], {
      cwd: REPO,
      encoding: "utf8",
      timeout: 90_000,
      windowsHide: true,
      // sk-test's quiet mode: the window opens behind and never takes the foreground
      // (crates/sk-app/src/quiet.rs).
      env: { ...process.env, SK_WINDOW_FOCUS: "never" },
    });
    expect(r.status, r.stderr).toBe(0);
    const out = JSON.parse(r.stdout.trim().split("\n").pop()!);
    const first = out.first;
    expect(first.nativeCalls).toEqual({
      id: expect.any(Number),
      app: "app",
      plugin: [`${first.nativeCalls.id}/embed`, 18, ["Error", "no such luck", ""]],
    });

    expect(out.uiHandleMatched).toBe(true);
    expect(out.workerHasHandle).toBe(false);
    expect(first.available).toBe(true);
    expect(first.point).toEqual({ ok: { x: 2, y: 3 } });
    expect(first.refuse).toEqual({ error: "Error", message: "no such luck" });
    expect(first.badArgument.error).toBe("TypeError");
    // A function runs inside the call; a task on a worker, settling a promise.
    expect(first.uiThread).toBe("skathi");
    expect(first.worker.ok).toMatch(/^skathi-task-\d+$/);
    expect(first.sum).toBe(5);
    expect(first.double).toEqual({ ok: 42 });
    expect(first.doubleZero).toMatchObject({ error: "Error", message: "zero has no double worth computing" });
    expect(first.crash.error).toBe("Error");
    expect(first.legacy).toEqual({ ok: { pong: "hello" } });
    expect(first.bytes).toEqual({
      checksum: 6,
      checksumBuffer: 9,
      checksumArray: 13,
      reversed: "Uint8Array:3,2,1",
      repeated: "Uint8Array:7,8,7,8",
    });
    // A NativeBuffer crosses as its memory: written in place, lent to a task and back as the same
    // object, and never freed under Rust by the app.
    expect(first.nativeBuffers).toEqual({
      made: [true, true, "Uint8Array:0,1,2,3"],
      inverted: "Uint8Array:255,0",
      copied: [2, "Uint8Array:7,8,0"],
      aliased: { error: "TypeError", message: expect.any(String) },
      aliasedView: { error: "TypeError", message: expect.any(String) },
      away: { buffer: 0, busy: { error: "InvalidStateError", message: expect.any(String) } },
      brightened: [true, true, "Uint8Array:11,12,255"],
      freedDuringTask: true,
      freedDuringCall: [4096, 4096, true, true],
      freedArgument: { error: "InvalidStateError", message: expect.any(String) },
    });
    // The worker's result wakes the JS thread directly, not at the next frame.
    console.log(`task round trip: median ${first.roundTrip.median} ms, p95 ${first.roundTrip.p95} ms`);
    expect(first.roundTrip.median).toBeLessThan(2);
    expect(first.burst).toBe(2000);
    expect(out.second).toEqual({ tick: { n: 1 }, pluginTicks: 1 });
    expect(out.third).toEqual({ legacy: { n: 2 } });
    expect(out.undeclared).not.toBeNull();
    expect(out.exit.clean).toBe(true);
    expect(out.exit.summary).toMatch(/^close\(\): hid 1 window\(s\)/);
    expect(out.emitAfterClose).toBe("the app has closed");
    expect(r.stderr).toContain("payload from the embedder");
  },
  1_100_000,
);

test.skipIf(!WINDOWS)(
  "an embedded app whose entry throws ends unclean with the error, and the embedder hears it",
  async () => {
    // Built by the first test.
    expect(existsSync(EXE)).toBe(true);
    run("bun", ["packages/cli/cli/sk.ts", "build", "packages/test/fixtures/entry-throws", "--payload-only"], 120_000);
    const payload = join(REPO, "packages", "test", "fixtures", "entry-throws", "dist", "debug", ".sk", "app.skpk");
    // stdin stays open: the example closes the app when it ends.
    const child = Bun.spawn([EXE, payload], {
      cwd: REPO,
      stdin: "pipe",
      stdout: "pipe",
      stderr: "pipe",
      windowsHide: true,
      env: { ...process.env, SK_WINDOW_FOCUS: "never" },
    });
    const timer = setTimeout(() => child.kill(), 30_000);
    const [stdout, stderr] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text()]);
    await child.exited;
    clearTimeout(timer);
    expect(child.signalCode, stderr).toBeNull();
    expect(stdout).toContain("the app closed (NOT clean)");
    expect(stdout).toContain("entry-throws fixture: startup failed on purpose");
  },
  180_000,
);

type Child = Bun.Subprocess<"pipe", "pipe">;

/** The example as a program of its own, and the devtools of the app in it. */
async function embedded(args: string[], use: (app: Client, child: Child, slotDir: string) => Promise<void>) {
  // Built by the first test.
  expect(existsSync(EXE)).toBe(true);
  const child = Bun.spawn([EXE, PAYLOAD, ...args], {
    cwd: REPO,
    stdin: "pipe",
    stdout: "pipe",
    stderr: "ignore",
    windowsHide: true,
    env: { ...process.env, SK_WINDOW_FOCUS: "never" },
  });
  let app: Client | undefined;
  try {
    const slotDir = packagedSlot("sk-test-embed", child.pid);
    await until("the devtools", async () => existsSync(join(slotDir, "devtools.json")));
    app = new Client({ slotDir });
    await use(app, child, slotDir);
  } finally {
    app?.close();
    child.kill();
    await child.exited;
  }
}
/** What the example printed about pauses and its end, once it has ended. */
async function heard(child: Child): Promise<string[]> {
  const lines = (await new Response(child.stdout).text()).split(/\r?\n/);
  const told = lines.map((line) => /^(?:(?:pause|resume) .*|the app closed \(.*?\))/.exec(line)?.[0]);
  return told.filter((line) => line !== undefined);
}
const LATER = "void setTimeout(function later() {\n  debugger;\n  globalThis.done = 1;\n})";

test.skipIf(!WINDOWS)(
  "an embedded app cannot be paused unless its program allows it",
  () =>
    embedded([], async (app) => {
      expect((await app.ask("ping")).data.features).not.toContain("debug");
      for (const op of ["enable", "pause", "status"])
        expect(await app.ask("debug", { op })).toMatchObject({ ok: false });
      expect((await app.ask("eval", { js: "debugger; 1" })).data.value).toBe(1);
    }),
  60_000,
);

test.skipIf(!WINDOWS)(
  "a program that allows the debugger hears of each pause, runs on in it, and can close the paused app",
  () =>
    embedded(["--debugger=allow"], async (app, child) => {
      await app.debug("enable");
      await app.ask("eval", { js: LATER });
      const paused = await app.pause();
      expect(paused.function).toBe("later");
      await app.debug("step", { kind: "over" });
      expect((await app.pause()).pause).toBe(paused.pause + 1);
      // Read on another thread, while that of the app stands.
      child.stdin.write("close\n");
      child.stdin.flush();
      expect(await heard(child)).toEqual([
        "pause main on skathi",
        "resume main on skathi",
        "pause main on skathi",
        "resume main on skathi",
        "the app closed (clean)",
      ]);
    }),
  60_000,
);

test.skipIf(!WINDOWS)(
  "a pause that the program refuses does not happen, and the debugger says why",
  () =>
    embedded(["--debugger=refuse"], async (app, child, slotDir) => {
      await app.debug("enable");
      const waiting = app.ask("debug", { op: "wait", timeoutMs: 5000 });
      expect((await app.ask("eval", { js: "debugger; debugger; 1" })).data.value).toBe(1);
      const { paused, refused } = await app.debug("status");
      expect(paused).toBeNull();
      expect(await waiting).toMatchObject({ ok: false, error: refused });
      const inspector = await launch({ app: "devtools", inspector: { slotDir } as SkApp });
      try {
        const { sources } = await controls(inspector).wait((s) => s.sources.refusal !== null);
        expect(sources).toMatchObject({ refusal: refused, available: true, paused: null });
      } finally {
        await inspector.close();
      }
      child.stdin.write("close\n");
      child.stdin.flush();
      const asked = "pause main on skathi";
      expect(await heard(child)).toEqual([asked, asked, "the app closed (clean)"]);
    }),
  60_000,
);

test.skipIf(!WINDOWS)(
  "a program may close the app while it is asked about a pause",
  () =>
    embedded(["--debugger=close"], async (app, child) => {
      await app.debug("enable");
      void app.ask("eval", { js: LATER });
      expect(await heard(child)).toEqual(["pause main on skathi", "resume main on skathi", "the app closed (clean)"]);
    }),
  60_000,
);

test.skipIf(!WINDOWS)(
  "a program that closes the app hears that the pause of a worker is over before the app is",
  () =>
    embedded(["--debugger=allow"], async (app, child) => {
      await app.debug("enable");
      await app.ask("eval", {
        js: 'globalThis.w = new Worker(URL.createObjectURL(new Blob(["debugger;"]))); 0',
      });
      const { contexts } = await app.debug("wait", { timeoutMs: 5000 });
      const name = contexts.find((each: { paused?: number }) => each.paused).context;
      expect(name).toStartWith("worker:");
      child.stdin.write("close\n");
      child.stdin.flush();
      const [pause, resume, end, ...rest] = await heard(child);
      expect(pause).toStartWith(`pause ${name} on `);
      expect(resume).toStartWith(`resume ${name} on `);
      expect([end, rest]).toEqual(["the app closed (clean)", []]);
    }),
  60_000,
);
