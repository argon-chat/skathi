import { expect, test } from "bun:test";
import { appendFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { create } from "../../cli/cli/create";
import { hostInfo } from "../../cli/cli/host";
import { launch } from "../src/index";
import { readHandshake, Wire } from "../src/wire";
import { session } from "./_devtools-session";
import { until } from "./_edited-app";
import { withFirstFrame } from "./_first-frame";
import { build, miniHost, miniPlatform, miniWorkDir, removeMiniWorkDir } from "./_mini-app";
import { controls } from "./_native-inspector";

const enabled = miniHost && hostInfo(miniHost).devtools;

test.skipIf(!enabled)(
  "mini AOT keeps F12 and live inspectors connected across unsupported JS commands",
  async () => {
    const work = miniWorkDir();
    const target = join(work, "source");
    const name = "mini-devtools";
    try {
      create(target, { name, template: "minimal", platforms: [miniPlatform], agents: "none" });
      appendFileSync(
        join(target, "src", "main.ts"),
        `
import { appDevtools } from "skathi:app";
console.log("mini-ready", appDevtools.isEnabled());
console.table([{ item: "mini-row", count: 7 }]);
`,
      );
      const { out: exe } = await build(work, "out", target, "debug");
      const app = await launch({
        app: name,
        exe,
        packaged: name,
        env: { SK_DEVTOOLS: "", SK_DEVTOOLS_RAISE: "off", SK_DEVTOOLS_SETTINGS: join(work, "settings.json") },
      });
      let wire: Wire | undefined;
      try {
        const node = (await app.query(".count")).nodes[0]!.id;
        const ping: { features: string[]; noDebugger: string } = await app.send("ping");
        expect(ping.noDebugger).toContain("Mini AOT");
        expect(ping.features).toEqual(expect.arrayContaining(["mini-aot", "tree-diff", "components", "style-set"]));
        for (const unsupported of ["debug", "heap", "$0", "complete", "net-frames"]) {
          expect(ping.features).not.toContain(unsupported);
        }
        await session(app.slotDir, async (send, next) => {
          send({ id: 1, sub: ["tree", "logs", "net", "perf", "components"], depth: 32 });
          expect((await next((m) => m.id === 1)).data).toMatchObject({ features: ping.features });
          await next((m) => m.event === "tree");
          for (const cmd of ["debug", "eval", "complete", "heap", "isolates", "net_frames"]) {
            send({ id: 2, cmd, js: "1+2" });
            expect(await next((m) => m.id === 2)).toMatchObject({
              ok: false,
              unavailable: true,
              error: expect.stringContaining("Mini AOT"),
            });
          }
          send({ id: 3, cmd: "dom-edit", op: "attr", node, name: "data-mini", value: "seen" });
          expect((await next((m) => m.id === 3)).ok).toBe(true);
          await next((m) => m.event === "tree-diff" && !!m.changed?.some((row) => row.props?.["data-mini"] === "seen"));
        });
        await app.send("dom-edit", { op: "scroll-into-view", node });
        await app.send("style-set", { node, property: "margin-left", value: "13px" });
        expect(await app.send("styles", { node, css: true })).toMatchObject({ css: { "margin-left": "13px" } });
        const memory = await app.send("mem", { gc: true, regions: true });
        if (miniPlatform === "linux") expect(memory).toMatchObject({ supported: false, reason: expect.any(String) });
        else expect(memory).toMatchObject({ jsc: { objects: expect.any(Number) }, gc: { ms: expect.any(Number) } });
        expect(await app.send("permissions")).toHaveProperty("states");
        expect((await app.logs()).entries.some((line) => line.text.includes("mini-row"))).toBe(true);
        await app.press("F12");
        const { inspectors }: { inspectors: { pid: number }[] } = await app.send("windows");
        const slot = join(tmpdir(), "skathi", "devtools", String(app.pid));
        const handshake = await until("the mini inspector to open", async () => {
          try {
            const info = readHandshake(slot);
            return info.pid === inspectors[0]?.pid ? info : null;
          } catch {
            return null;
          }
        });
        wire = new Wire(handshake);
        const ui = controls(wire);
        const state = await ui.wait((s) => s.pid === app.pid && s.rows.length > 0);
        expect(state.sources.available).toBe(false);
        expect(state.sources.unavailable).toContain("Mini AOT");
        await ui.action("panel", { panel: "Console" });
        await ui.wait((s) => s.lines.some((line) => line.text.includes("mini-ready true")));
        await ui.action("panel", { panel: "Network" });
        await ui.wait((s) => s.network.length > 0);
        await ui.action("panel", { panel: "Performance" });
        await ui.wait((s) => s.samples > 0);
        await ui.action("panel", { panel: "Memory" });
        await ui.wait((s) =>
          miniPlatform === "linux" ? s.tools.data.mem?.supported === false : !!s.tools.data.mem?.process,
        );
        expect((await ui.action("heap", { op: "open" })).heap.unavailable).toContain("Mini AOT");
        await ui.action("panel", { panel: "Components" });
        await ui.wait((s) => s.components.framework === "vue" && s.components.names.length > 0);
        await app.locator(".button").first().click();
        expect(await app.locator(".count").textContent()).toBe("1 click");
      } finally {
        wire?.close();
        await app.close();
      }
      appendFileSync(join(target, "src", "main.ts"), "\nappDevtools.enable();\n");
      const release = await build(work, "release", target, "release");
      const slot = join(work, "locked");
      await withFirstFrame(
        release.out,
        { ...process.env, SK_DIST: slot, SK_DEVTOOLS: "1", SK_SINGLE_INSTANCE: "0" },
        () => expect(existsSync(join(slot, "devtools.json"))).toBe(false),
      );
    } finally {
      await removeMiniWorkDir(work);
    }
  },
  180_000,
);
