// SK_MINI_HOST=<prod Mini exe with devtools> bun test ./packages/test/specs/mini-web.ts
import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { cpSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { create } from "../../cli/cli/create";
import { resolveHost } from "../../cli/cli/host";
import type { SkApp } from "../src/app";

// The host itself can live in the artifacts directory.
process.env.SK_TEST_ARTIFACTS_READY = "1";
const { ARTIFACTS_DIR, launch, skExpect } = await import("../src/index");
const { build, miniHost, miniPlatform, miniWorkDir, removeMiniWorkDir } = await import("./_mini-app");
if (!miniHost || !resolveHost({ host: miniHost, variant: "mini" }).info.devtools)
  throw Error("Set SK_MINI_HOST to a Windows x64, Linux x64 or macOS arm64 Mini host with devtools.");
mkdirSync(ARTIFACTS_DIR, { recursive: true });

type Check = (label: string, run: (app: SkApp) => Promise<void>) => void;

function echoServer() {
  return Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request, server) {
      if (server.upgrade(request)) return;
      if (request.method === "POST")
        return new Response("echo " + (await request.text()), { status: 201, headers: { "X-Check": "ok" } });
      return new Response("local");
    },
    websocket: {
      message(socket, data) {
        socket.send("reply " + data);
      },
    },
  });
}

function fixture(name: string, register: (check: Check) => void) {
  describe(`Mini AOT · ${name}`, () => {
    let work: string;
    let app: SkApp;
    let server: ReturnType<typeof echoServer> | undefined;
    beforeAll(async () => {
      work = miniWorkDir();
      const target = join(work, "source");
      const id = "mini-web-" + name;
      create(target, { name: id, template: "minimal", platforms: [miniPlatform], agents: "none", keepDevtools: true });
      cpSync(join(import.meta.dir, "../fixtures/mini", name, "src"), join(target, "src"), { recursive: true });
      if (name === "transport") {
        server = echoServer();
        const main = join(target, "src/main.ts");
        writeFileSync(main, `localStorage.setItem("port", "${server.port}");\n` + readFileSync(main, "utf8"));
      }
      const { out: exe } = await build(work, "out", target, "release");
      if (name === "websuite") writeFileSync(join(dirname(exe), "beside-exe.txt"), "not a packaged asset");
      app = await launch({
        app: id,
        packaged: id,
        exe,
        window: [920, 820],
        env: {
          SK_DATA_DIR: join(work, "profile"),
          SK_DEVTOOLS_SETTINGS: join(work, "settings.json"),
          SK_WINDOW_FOCUS: "never",
          SK_SINGLE_INSTANCE: "0",
        },
      });
      const ping: unknown = await app.send("ping");
      expect(ping).toMatchObject({ features: expect.arrayContaining(["mini-aot"]) });
      await app.expectNoErrors();
    }, 240_000);

    afterAll(async () => {
      try {
        if (app) {
          await app.expectNoErrors();
          const { entries, dropped } = await app.logs();
          expect(dropped ?? 0).toBe(0);
          expect(entries.filter((e) => /\[js dispatch\]|unhandled rejection|uncaught/i.test(e.text))).toEqual([]);
        }
      } finally {
        await app?.close();
        await server?.stop(true);
        if (work) await removeMiniWorkDir(work);
      }
    }, 30_000);

    register((label, run) => {
      test(
        label,
        async () => {
          try {
            await run(app);
          } catch (error) {
            console.error(`Host log: ${app.hostLog}\n${await app.tailLogs()}`);
            throw error;
          }
        },
        30_000,
      );
    });
  });
}

function probes(name: "websuite" | "advanced" | "transport", cases: [string, string][]) {
  fixture(name, (check) => {
    let runs = 0;
    for (const pass of [1, 2]) {
      for (const [index, [label, expected]] of cases.entries()) {
        check(`${label} · pass ${pass}`, async (app) => {
          const buttons = app.locator("button");
          if (index === 0) await skExpect(buttons).toHaveCount(cases.length);
          const button = buttons.nth(index);
          expect(await button.textContent()).toBe(label);
          await button.click();
          if (name !== "transport") await skExpect(app.locator("section span")).toHaveText(label + " / " + ++runs);
          const result = app.locator(name === "transport" ? "main span" : "section strong");
          await skExpect(result).toHaveText(expected);
        });
      }
    }
  });
}

fixture("queue", (check) => {
  check("microtasks, await, rejection, Promise.all and finally", async (app) => {
    const lines = app.locator("main span");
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
    expect(await lines.count()).toBe(0);
    await app.locator("button").click();
    await skExpect(lines).toHaveCount(expected.length);
    expect((await lines.all()).map((line) => line.text)).toEqual(expected);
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
]);

probes("transport", [
  ["fetch", "201 ok echo probe Ω"],
  ["XMLHttpRequest", "200 local"],
  ["WebSocket", "reply Skathi"],
  ["Web Crypto", new Bun.CryptoHasher("sha256").update("Skathi").digest("hex")],
  ["FileReader", "data Ω"],
  ["gzip", "small payload"],
]);

fixture("device", (check) => {
  check("WebGPU buffer readback", async (app) => {
    const state = skExpect(app.locator(".state"));
    await state.toHaveText("Ready");
    await app.locator("button").click();
    await state.toHaveText("Verified");
    await skExpect(app.locator("section strong").nth(2)).toHaveText("16 / 16 bytes");
  });
});
