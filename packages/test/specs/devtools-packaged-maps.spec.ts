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

const JOBS = `interface Job {
  size: number;
}

function weigh(job: Job): number {
  const weight = job.size * 3;
  return weight;
}

self.onmessage = (event: MessageEvent<Job>) => self.postMessage(weigh(event.data));
`;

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
  const jobs = () => file().replace("price.ts", "jobs.ts");

  beforeAll(async () => {
    mkdirSync(WORK_DIR, { recursive: true });
    root = mkdtempSync(join(WORK_DIR, "packaged-maps-"));
    mkdirSync(join(root, "src"));
    writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "sk-test-maps", assets: [] }));
    writeFileSync(join(root, "src", "price.ts"), PRICE);
    writeFileSync(join(root, "src", "jobs.ts"), JOBS);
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
const worker = new Worker(new URL("./jobs.ts", import.meta.url), { type: "module" });
worker.onmessage = ({ data }) => (total.value = data);
</script>

<template>
  <button class="buy" @click="total = price(2)">Buy</button>
  <button class="weigh" @click="worker.postMessage({ size: 2 })">Weigh</button>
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
    expect(readFileSync(built.exe).includes("interface Job")).toBe(false);
  });

  test(
    "a worker stops and shows its stack in its sources",
    async () => {
      const app = await run(built.exe, "packaged-maps-worker");
      const c = new Client(app);
      const set = await c.debug("break", { url: "src/jobs.ts", line: 7 });
      app
        .locator(".weigh")
        .click()
        .catch(() => {});
      const paused = await c.pause();
      expect(paused).toMatchObject({ breakpoint: set.breakpoint, code: "return weight;" });
      expect(paused.place).toMatchObject({ file: jobs(), line: 7 });
      const { context } = paused.place;
      expect(context).toStartWith("worker:");
      const { frames } = await c.debug("stack", { context });
      expect(frames.map((f: { place: object }) => f.place)).toMatchObject([
        { file: jobs(), line: 7 },
        { file: jobs(), line: 10 },
      ]);
      expect((await c.debug("eval", { context, expression: "job.size * 5" })).result.text).toBe("10");
      expect((await c.debug("scripts")).workerFiles).toEqual([jobs()]);
      await c.debug("resume", { context });
      await c.debug("detach");
      c.close();
    },
    T,
  );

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

      const variables = async (): Promise<Record<string, string | undefined>> => {
        const { scopes } = await c.debug("scopes");
        const own = scopes
          .filter((s: { local: boolean }) => s.local)
          .flatMap((s: { variables: object[] }) => s.variables);
        return Object.fromEntries(own.map((v: { name: string; value: { text: string } }) => [v.name, v.value?.text]));
      };
      expect(await variables()).toMatchObject({ n: "2", sum: "2" });
      expect((await c.debug("eval", { expression: "sum + rate.tax" })).result.text).toBe("3");
      expect((await c.debug("eval", { expression: "({ sum }).sum" })).result.text).toBe("2");
      expect((await c.debug("eval", { expression: "rates.length" })).result.text).toBe("1");
      await c.debug("set", { name: "sum", expression: "n * 10" });
      expect(await variables()).toMatchObject({ sum: "20" });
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
      const early = await c.debug("break", { url: "src/price.ts", line: LINE });
      expect(early.places).toEqual([]);

      const inspector = await launch({ app: "devtools", inspector: app });
      opened.push(inspector);
      const ui = controls(inspector);
      await ui.wait((s) => s.rows.length > 0);
      await ui.key("ctrl+9");
      await ui.action("sources", { op: "debugger", on: true });
      await ui.wait((s) => s.sources.lacksSymbols);
      await ui.action("sources", { op: "symbols", folder: other });
      await ui.wait((s) => s.sources.error?.includes("no source map of this build") === true);
      // The folder of the release has it in `.sk/symbols`.
      await ui.action("sources", { op: "symbols", folder: from });
      const shown = await ui.wait((s) => s.sources.open?.path?.endsWith("App.vue") === true && s.sources.open.shown);
      expect(shown.sources).toMatchObject({ lacksSymbols: false, error: null });
      expect(shown.sources.files).toEqual(expect.arrayContaining([file(), jobs()]));

      const { breakpoints } = await c.debug("status");
      expect(breakpoints).toMatchObject([{ places: [{ file: file(), line: LINE }] }]);
      c.close();
    },
    T,
  );
});
