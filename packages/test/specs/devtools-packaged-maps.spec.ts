// The debugger in the source files of a packaged app, by the map `sk build` leaves beside it.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { copyFileSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { EDITION, launch, packagedExe, WINDOWS, WORK_DIR, type SkApp } from "../src/index";
import { readPayload } from "../../cli/cli/payload";
import { Client } from "./_debug-client";
import { until } from "./_edited-app";
import { controls } from "./_native-inspector";

const T = 60_000;
const BUILD_T = 20 * 60_000;

const PRICE = `interface Rate {
  tax: number;
}

const rates: Rate[] = [{ tax: 1 }];

export function price(n: number): number {
  let sum = n;
  for (const rate of rates) {
    sum += rate.tax;
  }
  return sum;
}
`;

const LINE = 10;

describe.skipIf(!WINDOWS || EDITION !== "desktop")("a packaged app beside its .sk/symbols", () => {
  let root: string;
  let built: Awaited<ReturnType<typeof packagedExe>>;
  const opened: SkApp[] = [];
  const run = async (exe: string, label: string): Promise<SkApp> => {
    const app = await launch({ app: label, exe, packaged: built.name, label, env: { SK_DEVTOOLS: "" } });
    opened.push(app);
    return app;
  };
  const click = (app: SkApp) =>
    app
      .locator(".buy")
      .click()
      .catch(() => {});
  const file = () => join(root, "src", "price.ts").replaceAll("\\", "/");

  beforeAll(async () => {
    mkdirSync(WORK_DIR, { recursive: true });
    root = mkdtempSync(join(WORK_DIR, "packaged-maps-"));
    mkdirSync(join(root, "src"));
    writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "sk-test-maps", assets: [] }));
    writeFileSync(join(root, "src", "price.ts"), PRICE);
    writeFileSync(
      join(root, "src", "main.ts"),
      `import { createApp } from "vue";\nimport App from "./App.vue";\n\ncreateApp(App).mount();\n`,
    );
    writeFileSync(
      join(root, "src", "App.vue"),
      `<script setup lang="ts">
import { ref } from "vue";
import { price } from "./price";

const total = ref(0);
</script>

<template>
  <button class="buy" @click="total = price(2)">Buy</button>
  <p class="total">{{ total }}</p>
</template>
`,
    );
    built = await packagedExe({ app: root, label: "packaged-maps" });
  }, BUILD_T);
  afterAll(async () => {
    for (const app of opened) await app.close();
    // Windows holds the exe of a stopped app for a moment.
    await until("the exe to be free", async () => {
      try {
        rmSync(root, { recursive: true, force: true });
        return true;
      } catch {
        return false;
      }
    });
  });

  test("the payload has neither the map nor the source", () => {
    const payload = readPayload(new Uint8Array(readFileSync(built.result.skpk)));
    expect(payload.entries.some((entry) => entry.name.includes(".map"))).toBe(false);
    expect(readFileSync(built.exe).includes("interface Rate")).toBe(false);
  });

  test(
    "stops, steps and lists files by the lines of the sources",
    async () => {
      const app = await run(built.exe, "packaged-maps");
      const c = new Client(app);
      const set = await c.debug("break", { url: "src/price.ts", line: LINE });
      expect(set.places).toMatchObject([{ file: file(), line: LINE }]);
      click(app);
      const paused = await c.pause();
      expect(paused.code).toBe("sum += rate.tax;");
      expect(paused.place).toMatchObject({ file: file(), line: LINE });
      const { frames } = await c.debug("stack");
      const files: string[] = frames.map((f: { place: { file: string } }) => f.place.file);
      expect(files.slice(0, 2)).toEqual([file(), file().replace("price.ts", "App.vue")]);
      const vue = frames.filter((_: unknown, i: number) => files[i]!.includes("/node_modules/@vue/"));
      expect(vue.length).toBeGreaterThan(0);
      expect(vue.every((f: { internal?: boolean }) => f.internal)).toBe(true);
      await c.debug("step", { kind: "over" });
      expect((await c.pause()).place.line).toBe(12);
      const { scripts } = await c.debug("scripts");
      const names = scripts.flatMap((s: { files?: string[] }) => s.files ?? []).map((f: string) => basename(f));
      expect(names).toEqual(expect.arrayContaining(["App.vue", "main.ts", "price.ts"]));
      await c.debug("detach");
      c.close();

      const inspector = await launch({ app: "devtools", inspector: app });
      opened.push(inspector);
      const ui = controls(inspector);
      await ui.wait((s) => s.rows.length > 0);
      await ui.key("ctrl+9");
      await ui.action("sources", { op: "debugger", on: true });
      await ui.wait((s) => s.sources.files.includes(file()));
      await ui.action("sources", { op: "open", file: file() });
      const shown = await ui.wait((s) => s.sources.open?.file === file() && s.sources.open.shown);
      expect(shown.sources.open!.lines).toBe(PRICE.split("\n").length);
      await ui.action("sources", { op: "toggle", line: LINE });
      await ui.wait((s) => s.sources.breakpoints[0]?.set === true);
      click(app);
      const at = await ui.wait((s) => s.sources.marked === LINE);
      expect(at.sources.paused?.at).toEqual({ file: file(), line: LINE });
      await ui.key("f8");
      await ui.wait((s) => !s.sources.paused);
      await ui.action("sources", { op: "toggle", line: LINE });
    },
    T,
  );

  test(
    "a copy of it takes the folder of its build, and no other",
    async () => {
      const away = join(root, "installed");
      mkdirSync(away);
      const from = dirname(built.exe);
      for (const name of readdirSync(from).filter((name) => /\.(dll|dat|skpk)$/.test(name)))
        copyFileSync(join(from, name), join(away, name));
      const exe = join(away, basename(built.exe).replace(".exe", "-away.exe"));
      copyFileSync(built.exe, exe);
      const app = await run(exe, "packaged-maps-away");
      const c = new Client(app);
      await c.debug("enable");
      const place = async () => {
        click(app);
        await c.debug("pause");
        const { place } = await until("a pause", async () => (await c.debug("wait", { timeoutMs: 5000 })).paused);
        await c.debug("resume");
        return place;
      };
      const before = await place();
      expect(before.file).toBeUndefined();
      expect(before.unmapped).toBeTruthy();
      const folder = join(from, ".sk", "symbols");
      const other = join(root, "other");
      mkdirSync(other);
      const manifest = JSON.parse(readFileSync(join(folder, "manifest.json"), "utf8"));
      manifest.files[0].debugId = "00000000-0000-4000-8000-000000000000";
      writeFileSync(join(other, "manifest.json"), JSON.stringify(manifest));
      copyFileSync(join(folder, "app.prod.js.map"), join(other, "app.prod.js.map"));
      expect(await c.ask("debug", { op: "symbols", folder: other })).toMatchObject({ ok: false });
      await c.debug("symbols", { folder });
      const set = await c.debug("break", { url: "src/price.ts", line: LINE });
      expect(set.places).toMatchObject([{ file: file(), line: LINE }]);
      c.close();
    },
    T,
  );
});
