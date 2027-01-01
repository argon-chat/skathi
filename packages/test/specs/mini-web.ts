// SK_MINI_HOST=<Mini> SK_HOST=<standard> bun test ./packages/test/specs/mini-web.ts
import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { cpSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { buildApp } from "../../cli/cli/build-app";
import { create } from "../../cli/cli/create";
import { resolveHost } from "../../cli/cli/host";
import { loadPayload } from "../../cli/cli/payload-info";
import { KIND, NAMES } from "../../cli/cli/skpk";
import type { SkApp } from "../src/app";

// The hosts themselves can live in the artifacts directory.
process.env.SK_TEST_ARTIFACTS_READY = "1";
const { ARTIFACTS_DIR, launch, skExpect } = await import("../src/index");
const { miniHost, miniPlatform, miniWorkDir, removeMiniWorkDir } = await import("./_mini-app");
const { until } = await import("./_edited-app");
const { echoServer } = await import("./_mini-web-server");
if (!miniHost) throw Error("Set SK_MINI_HOST to a Windows x64, Linux x64 or macOS arm64 Mini host with devtools.");
mkdirSync(ARTIFACTS_DIR, { recursive: true });

const mini = resolveHost({ host: miniHost, variant: "mini" });
const jsc = process.env.SK_HOST ? resolveHost({ variant: "standard" }) : null;
const hosts = jsc ? [jsc, mini] : [mini];
if (!jsc) console.log("Mini only. Set SK_HOST to the matching standard workload to compare with JSC.");
for (const { exe, info } of hosts) {
  const { variant, skathi, profile, protocol, cpu, features, icu, jscPin } = info;
  if (!info.devtools) throw Error(`The ${variant} workload needs devtools.`);
  const sha256 = new Bun.CryptoHasher("sha256").update(readFileSync(exe)).digest("hex");
  console.log(
    "Web API host",
    JSON.stringify({ variant, skathi, platform: miniPlatform, profile, protocol, cpu, features, icu, jscPin, sha256 }),
  );
}
if (jsc) {
  const engine = ["native-aot", "no-jsc", "no-jit", "no-wasm", "debugger"];
  const common = (features: string[]) => features.filter((f) => !engine.includes(f)).sort();
  expect(jsc.info.features).not.toContain("no-jsc");
  expect(common(mini.info.features)).toEqual(common(jsc.info.features));
  expect(mini.info.protocol).toBe(jsc.info.protocol);
  expect(mini.info.jscPin).toBe(jsc.info.jscPin);
  expect(mini.info.profile).toBe(jsc.info.profile);
  expect(mini.info.cpu).toEqual(jsc.info.cpu);
}

type Subject = {
  app: SkApp;
  start: () => Promise<SkApp>;
  runs: number;
  transport: ReturnType<typeof echoServer> | undefined;
};
type Result = string | string[];
type Check = (label: string, expected: Result, run: (subject: Subject) => Promise<Result>) => void;

async function checkLogs(app: SkApp) {
  await app.expectNoErrors();
  const { entries, dropped } = await app.logs();
  expect(dropped ?? 0).toBe(0);
  expect(entries.filter((e) => /\[js dispatch\]|unhandled rejection|uncaught/i.test(e.text))).toEqual([]);
}

async function shutdown(app: SkApp) {
  await checkLogs(app);
  await app.locator(".quit").click();
  await until("normal exit of " + app.label, async () => app.child.exitCode !== null || app.child.signalCode !== null);
  expect(app.child.exitCode, app.hostLog).toBe(0);
  await app.close();
}

function fixture(name: string, register: (check: Check) => void) {
  describe(`${jsc ? "JSC vs Mini AOT" : "Mini AOT"} · ${name}`, () => {
    let work: string;
    const subjects: Subject[] = [];
    let transport: ReturnType<typeof echoServer> | undefined;
    beforeAll(async () => {
      work = miniWorkDir();
      const target = join(work, "source");
      const id = "mini-web-" + name;
      create(target, { name: id, template: "minimal", platforms: [miniPlatform], agents: "none", keepDevtools: true });
      cpSync(join(import.meta.dir, "../fixtures/mini", name, "src"), join(target, "src"), { recursive: true });
      if (name === "transport") {
        transport = echoServer();
        const main = join(target, "src/main.ts");
        writeFileSync(main, `localStorage.setItem("port", "${transport.server.port}");\n` + readFileSync(main, "utf8"));
      }
      for (const host of hosts) {
        const aot = host === mini;
        const variant = host.info.variant;
        const out = join(work, variant);
        const { exe, native } = await buildApp({ target, out, host: host.exe, mode: "release", trim: false, aot });
        if (!exe || !!native !== aot) throw Error(`Unexpected ${variant} build of ${name}`);
        if (aot && name === "advanced") {
          const { payload } = loadPayload(exe);
          expect(payload.find(KIND.NATIVE_MANIFEST, NAMES.SCRIPTS_NATIVE_MANIFEST)).toBeTruthy();
          expect(payload.entries.some((e) => e.kind === KIND.SCRIPT || e.name.startsWith("_vn/fs/"))).toBe(false);
        }
        if (name === "websuite") writeFileSync(join(dirname(exe), "beside-exe.txt"), "not a packaged asset");
        const start = () =>
          launch({
            app: id,
            packaged: id,
            exe,
            label: `${id}-${variant}`,
            window: [920, 820],
            env: {
              SK_DATA_DIR: join(work, variant + "-profile"),
              SK_DEVTOOLS_SETTINGS: join(work, variant + "-settings.json"),
              SK_AUDIO_SILENT: "1",
              SK_WINDOW_FOCUS: "never",
              SK_SINGLE_INSTANCE: "0",
            },
          });
        const app = await start();
        subjects.push({ app, start, runs: 0, transport });
        const ping: { features: string[] } = await app.send("ping");
        expect(ping.features.includes("mini-aot")).toBe(aot);
        await app.expectNoErrors();
      }
      if (jsc) {
        const permissions = await Promise.all(
          subjects.map(async ({ app }) => {
            const { states, decisions } = await app.permissions();
            return { states, decisions };
          }),
        );
        expect(permissions[1]).toEqual(permissions[0]!);
      }
    }, 240_000);

    afterAll(async () => {
      try {
        for (const { app } of subjects) if (!app.closed) await checkLogs(app);
      } finally {
        for (const { app } of subjects) await app.close();
        await transport?.server.stop(true);
        if (work) await removeMiniWorkDir(work);
      }
    }, 30_000);

    register((label, expected, run) => {
      test(
        label,
        async () => {
          const results: Result[] = [];
          for (const subject of subjects) {
            try {
              results.push(await run(subject));
            } catch (error) {
              console.error(`Host log: ${subject.app.hostLog}\n${await subject.app.tailLogs()}`);
              throw error;
            }
          }
          if (jsc) expect(results[1], "Mini vs JSC").toEqual(results[0]!);
          expect(results[0], jsc ? "JSC" : "Mini").toEqual(expected);
        },
        60_000,
      );
    });
  });
}

async function probe(subject: Subject, index: number, label: string) {
  const { app, transport } = subject;
  const button = app.locator("button").nth(index);
  expect(await button.textContent()).toBe(label);
  await button.click();
  const seq = ++subject.runs;
  if (transport) {
    if (label === "Idle fetch") await transport.wake();
    if (label === "Fetch abort") await transport.expectAbort();
    return app.locator(`main span[data-finished="${seq}"]`).textContent();
  }
  await skExpect(app.locator("section span")).toHaveText(label + " / " + seq);
  const result = app.locator("section strong");
  await skExpect(result).not.toHaveText("Running");
  return result.textContent();
}

function probes(name: "websuite" | "advanced" | "transport", cases: [string, string][]) {
  fixture(name, (check) => {
    for (const pass of [1, 2]) {
      for (const [index, [label, expected]] of cases.entries()) {
        check(`${label} · pass ${pass}`, expected, async (subject) => {
          if (index === 0)
            await skExpect(subject.app.locator("button")).toHaveCount(cases.length + (name === "websuite" ? 0 : 2));
          return probe(subject, index, label);
        });
      }
    }
    if (name === "advanced") {
      check("IndexedDB rollback survives process restart", ["stored mint 81", "reopened mint 81"], async (subject) => {
        const first = await probe(subject, cases.length, "IndexedDB restart");
        await shutdown(subject.app);
        subject.app = await subject.start();
        subject.runs = 0;
        return [first, await probe(subject, cases.length, "IndexedDB restart")];
      });
    }
    if (name === "transport") {
      check("shutdown with a pending fetch", "Working", async ({ app, transport }) => {
        if (!transport) throw Error("Missing loopback server");
        const button = app.locator("button").nth(cases.length);
        expect(await button.textContent()).toBe("Pending fetch");
        await button.click();
        await transport.waitForPending(1);
        const status = await app.locator("main span").textContent();
        await shutdown(app);
        await transport.waitForPending(0);
        return status;
      });
    }
  });
}

fixture("descriptors", (check) => {
  const expected = [
    "Response.status function/undefined false true",
    "WebSocket.send function true false true",
    "ReadableStream.locked function/undefined false true",
    "IDBDatabase.transaction function true false true",
    "OffscreenCanvas.width function/function false true",
    "SubtleCrypto.digest function true false true",
    "OfflineAudioContext.startRendering function true false true",
    "GPUBuffer.mapAsync function true false true",
  ];
  check("Web API prototype descriptors", expected, async ({ app }) => {
    const rows = app.locator("p");
    await skExpect(rows).toHaveCount(expected.length);
    return (await rows.all()).map((row) => row.text ?? "");
  });
});

fixture("queue", (check) => {
  const expected = [
    "start",
    "sync",
    "queued",
    "then 7",
    "await 42",
    "caught reason",
    "all 2,3",
    "catch error",
    "finally",
  ];
  check("microtasks, await, rejection, Promise.all and finally", expected, async ({ app }) => {
    const lines = app.locator("main span");
    expect(await lines.count()).toBe(0);
    await app.locator("button").click();
    await skExpect(lines).toHaveCount(expected.length);
    return (await lines.all()).map((line) => line.text ?? "");
  });
});

probes("websuite", [
  ["URL", "https://demo.test/a/pack?name=a+b&z=7 last"],
  ["URLSearchParams", "abc 2 tag=x&pin=%26"],
  ["URLPattern", "42 false"],
  ["Headers", "x-count=2 / x-mode=A, B false"],
  ["Header rejection", "TypeError"],
  ["Text codec", "7 208 ZЯ🌍"],
  ["Encode into", "2 3 175 0"],
  ["Base64", "/0E= ÿA"],
  ["Blob", "4 text/plain Ω"],
  ["File", "beat.txt 125 true sk"],
  ["FormData", "red/blue green false"],
  ["URL across timer", "?a=5 true"],
  ["Path2D", "6 11 7 13 9"],
  ["ImageData", "srgb 1 2 192"],
  ["Request", "POST 2 true false line"],
  ["Response", "201 true yes 12 true"],
  ["Data fetch", "200 Skathi"],
  ["Local fetch", "404 404 404"],
  ["Blob fetch", "200 step revoked"],
  ["Events", "hit false true"],
  ["Abort", "abort true stopped stopped"],
  ["DOMException", "AbortError 20 cancelled"],
  ["Geometry", "12 6 5 7"],
  ["Performance", "true"],
  ["Stream", "a/b true false"],
  ["Structured clone", "8 42 true"],
  ["Navigator", `${{ macos: "MacIntel", linux: "Linux x86_64", windows: "Win32" }[miniPlatform]} true true`],
  ["XMLSerializer", "<note>a &amp; b</note>"],
  ["Document", "SPAN purple"],
]);

probes("advanced", [
  ["Offline audio", "4800 frames / 1000 Hz / true / closed"],
  ["WGSL compute", "5 27 124 1373"],
  ["Buffer aliases", [0x3344, 0x78, 0x7856, 0x5678].join(" ")],
  ["Buffer transfer", "0 0 true 19 205"],
  ["Canvas 2D", "10 20 30 255 / 0 0"],
  ["IndexedDB", "mint 81 / 0"],
  ["Offline samples", "0 707 1000 0 -1000 / 0 707 1000 0 -1000"],
  ["Second render", "complete 128 resolved 1 closed InvalidStateError"],
  ["Empty canvas region", "IndexSizeError 1"],
  ["AudioWorklet", "reply:42 closed"],
]);

probes("transport", [
  ["fetch", "201 ok echo probe Ω"],
  ["XMLHttpRequest", "200 local"],
  ["WebSocket", "reply Skathi"],
  ["Web Crypto", new Bun.CryptoHasher("sha256").update("Skathi").digest("hex")],
  ["FileReader", "data Ω"],
  ["gzip", "small payload"],
  ["Fetch abort", "65 abort AbortError true"],
  ["Stream cancel", "stop done cancelled false"],
  ["Digest rejection", "sync NotSupportedError"],
  ["WebSocket rejection", "SyntaxError"],
  ["Idle fetch", "204 awake"],
]);

fixture("device", (check) => {
  check("WebGPU buffer readback", "16 / 16 bytes", async ({ app }) => {
    const state = skExpect(app.locator(".state"));
    await state.toHaveText("Ready");
    await app.locator("button").click();
    await state.toHaveText("Verified");
    return app.locator("section strong").nth(2).textContent();
  });
});
