// The debugger in the lines of the source files, with the builder of `sk dev` watching them.

import { afterAll, afterEach, beforeAll, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { launch, LINUX, REPO, WORK_DIR, type SkApp } from "../src/index";

const T = 60_000;

const PRICE = `export interface Rate {
  tax: number;
  name?: string;
}

export function price(n: number): number {
  const rate: Rate = { tax: 1 };
  const sum = n + rate.tax;
  return sum;
}
`;

const VUE = {
  "main.ts": `import { createApp } from "vue";
import App from "./App.vue";

createApp(App).mount();
`,
  "price.ts": PRICE,
  "App.vue": `<script setup lang="ts">
import { ref } from "vue";
import { price } from "./price";

const items = ref<number[]>([1, 2]);
const total = ref(0);
</script>

<template>
  <main>
    <button class="buy" @click="total += price(items.length)">Buy</button>
    <button class="both" @click="price(1)" @focus="price(2)">Both</button>
    <p class="total">
      {{ total }}
    </p>
    <p v-for="item in items" :key="item">{{ item }}</p>
  </main>
</template>
`,
};

/** Two files of one name, and a package that is busy without calling the app. */
const PACKAGED = {
  "../package.json": `{ "name": "dt-maps-packaged", "private": true }`,
  "../node_modules/spinner/package.json": `{ "name": "spinner", "version": "1.0.0", "type": "module", "exports": "./index.js" }`,
  "../node_modules/spinner/index.js": `export function spin(n) {
  let sum = 0;
  for (let i = 0; i < n; i++) {
    sum += i % 7;
  }
  return sum;
}
`,
  "main.ts": VUE["main.ts"],
  "index.ts": `export function run(): string {
  const here = "src";
  return here;
}
Object.assign(globalThis, { index: 1 });
`,
  "lib/index.ts": `export function run(): string {
  const here = "lib";
  return here;
}
Object.assign(globalThis, { lib: 1 });
`,
  "App.vue": `<script setup lang="ts">
import { ref } from "vue";
import { spin } from "spinner";
import { run } from "./index";
import { run as runLib } from "./lib/index";

const out = ref<number | string>(0);
function busy(): void {
  out.value = spin(60000);
  out.value = run() + runLib();
}
</script>

<template>
  <button class="busy" @click="busy()">Busy</button>
</template>
`,
};

const SVELTE = {
  "main.ts": `import { mount } from "@skathi-native/runtime/svelte";
import App from "./App.svelte";

mount(App);
`,
  "price.ts": PRICE,
  "App.svelte": `<script lang="ts">
  import { price } from "./price";

  let total: number = $state(0);
  function buy(n: number): void {
    total = price(n);
  }
</script>

<button id="buy" onclick={() => buy(2)}>Buy</button>
<p id="total">
  total {total}
</p>
`,
};

type Place = {
  module?: string;
  file?: string;
  line: number;
  column: number;
  generated?: { line: number };
  outdated?: boolean;
  unmapped?: string;
};
type Breakpoint = { breakpoint: number; line: number; places: Place[]; note?: string };
type Paused = { reason: string; breakpoint?: number; function: string; place: Place; code: string };
type State = { paused: Paused | null; breakpoints: Breakpoint[] };

async function until<R>(what: string, probe: () => Promise<R>, more = () => ""): Promise<NonNullable<R>> {
  const end = Date.now() + 15_000;
  for (;;) {
    const value = await probe();
    if (value) return value;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}\n${more()}`);
    await Bun.sleep(25);
  }
}

/** An app of its own whose files the tests edit. */
class Edited {
  readonly dir = mkdtempSync(join(WORK_DIR, "source-maps-"));
  app!: SkApp;
  /** What the builder said. */
  built = "";
  #watcher: { kill(): void; exited: Promise<number> } | undefined;

  constructor(
    readonly name: string,
    readonly files: Record<string, string>,
  ) {
    writeFileSync(join(this.dir, "sk.config.json"), JSON.stringify({ name }));
    for (const [file, text] of Object.entries(files)) this.write(file, text);
  }
  path(file: string): string {
    return join(this.dir, "src", file);
  }
  write(file: string, text: string): void {
    mkdirSync(dirname(this.path(file)), { recursive: true });
    writeFileSync(this.path(file), text);
  }
  read(file: string): string {
    return readFileSync(this.path(file), "utf8");
  }
  /** The line of a file, as it is now, that has `text`. */
  line(file: string, text: string): number {
    const at = this.read(file)
      .split("\n")
      .findIndex((line) => line.includes(text));
    expect(at).toBeGreaterThanOrEqual(0);
    return at + 1;
  }
  async start(): Promise<void> {
    const entry = relative(REPO, this.path("main.ts")).replaceAll("\\", "/");
    this.app = await launch({ app: entry, label: this.name, env: { SK_DEVTOOLS: "" } });
    const watcher = Bun.spawn(["bun", "--no-install", "build.ts", this.path("main.ts"), this.app.slotDir, "--watch"], {
      windowsHide: true,
      stdin: "ignore",
      cwd: join(REPO, "packages/cli"),
      stdout: "pipe",
      stderr: "pipe",
      env: { ...process.env, SK_OWNER_PID: String(process.pid) },
    });
    this.#watcher = watcher;
    const read = async (stream: ReadableStream<Uint8Array>): Promise<void> => {
      for await (const part of stream) this.built += new TextDecoder().decode(part);
    };
    void read(watcher.stdout);
    void read(watcher.stderr);
    await this.until("the builder", async () => this.built.includes("watching"));
  }
  async stop(): Promise<void> {
    this.#watcher?.kill();
    await this.#watcher?.exited;
    await this.app?.close();
    rmSync(this.dir, { recursive: true, force: true });
  }
  until<R>(what: string, probe: () => Promise<R>): Promise<NonNullable<R>> {
    return until(what, probe, () => this.built);
  }
  debug<R = State>(op: string, args: Record<string, unknown> = {}): Promise<R> {
    return this.app.send("debug", { op, session: "maps", ...args }) as Promise<R>;
  }
  break(file: string, line: number, more = {}): Promise<Breakpoint> {
    return this.debug("break", { url: `src/${file}`, line, ...more });
  }
  /** Not awaited: it ends with a pause. */
  click(selector: string): void {
    this.app
      .locator(selector)
      .click()
      .catch(() => {});
  }
  async pause(): Promise<Paused> {
    const { paused } = await this.debug("wait", { timeoutMs: 5000 });
    if (!paused) throw new Error("the app did not pause");
    return paused;
  }
  async step(kind: string, more = {}): Promise<Paused | null> {
    await this.debug("step", { kind, ...more });
    return (await this.debug("wait", { timeoutMs: 1500 })).paused;
  }
  async breakpoint(id: number): Promise<Breakpoint> {
    const { breakpoints } = await this.debug("status");
    return breakpoints.find((b) => b.breakpoint === id)!;
  }
  async reset(): Promise<void> {
    await this.debug("detach");
    await this.until("the app to run", async () => !(await this.app.send("debug", { op: "status" })).paused);
  }
}

const lines = (places: Place[]): number[] => places.map((place) => place.line);

// Nothing pauses on Linux.
describe.skipIf(LINUX)("source maps in the debugger", () => {
  mkdirSync(WORK_DIR, { recursive: true });

  describe("of a Vue app", () => {
    let vue: Edited;
    beforeAll(async () => {
      vue = new Edited("dt-maps-vue", VUE);
      await vue.start();
    }, T);
    afterEach(() => vue.reset());
    afterAll(() => vue.stop());

    test(
      "a TypeScript line stops, steps and shows as it was written",
      async () => {
        const line = vue.line("price.ts", "const sum");
        const set = await vue.break("price.ts", line);
        expect(set.places).toMatchObject([{ line, column: 3 }]);
        expect(set.places[0]!.generated!.line).not.toBe(line);
        expect(set.places[0]!.file).toBe(vue.path("price.ts").replaceAll("\\", "/"));

        vue.click(".buy");
        const paused = await vue.pause();
        expect(paused).toMatchObject({ breakpoint: set.breakpoint, function: "price", place: { line } });
        expect(paused.code.trim()).toBe("const sum = n + rate.tax;");
        const { frames } = await vue.debug<{ frames: { place: Place }[] }>("stack");
        expect(frames[1]!.place).toMatchObject({ line: vue.line("App.vue", "total += price") });
        const source = await vue.debug<{ text: string }>("source", { url: "src/price.ts" });
        expect(source.text).toBe(PRICE);

        const returns = line + 1;
        expect(await vue.step("to", { line: returns })).toMatchObject({ reason: "step", place: { line: returns } });
      },
      T,
    );

    test(
      "a template line stops in each function made of it, and in the one that renders it",
      async () => {
        const both = vue.line("App.vue", "@focus");
        const two = await vue.break("App.vue", both);
        expect(lines(two.places)).toEqual([both, both]);
        const second = VUE["App.vue"].split("\n")[both - 1]!.indexOf("price(2)") + 1;
        const one = await vue.break("App.vue", both, { column: second });
        expect(one.places).toMatchObject([{ line: both, column: second }]);

        const list = vue.line("App.vue", "v-for");
        const each = await vue.break("App.vue", list);
        await vue.debug("unbreak", { breakpoint: two.breakpoint });
        const text = await vue.break("App.vue", vue.line("App.vue", "{{ total }}"));
        expect(text.places).toHaveLength(1);
        vue.click(".buy");
        expect(await vue.pause()).toMatchObject({ breakpoint: text.breakpoint });
        await vue.debug("resume");
        expect(await vue.pause()).toMatchObject({ breakpoint: each.breakpoint, place: { line: list } });

        const nowhere = await vue.break("App.vue", vue.line("App.vue", "</template>"));
        expect(nowhere.places).toEqual([]);
        expect(nowhere.note).toBeTruthy();
      },
      T,
    );

    test(
      "a step passes over what the compiler and the packages added",
      async () => {
        const handler = vue.line("App.vue", "total += price");
        const { breakpoint } = await vue.break("App.vue", handler);
        vue.click(".buy");
        await vue.pause();
        await vue.debug("unbreak", { breakpoint });
        // Through the getters of the compiled component and Vue's proxies.
        const first = vue.line("price.ts", "const rate");
        expect(await vue.step("into")).toMatchObject({ function: "price", place: { line: first } });
        expect(await vue.step("over")).toMatchObject({ place: { line: first + 1 } });
        // Not in the component's code around the handler, nor in Vue's.
        await vue.step("out");
        expect((await vue.debug("status")).paused).toBeNull();
      },
      T,
    );

    test(
      "a breakpoint follows its line through hot updates",
      async () => {
        const line = vue.line("price.ts", "const sum");
        const { breakpoint } = await vue.break("price.ts", line);
        const at = async (): Promise<number[]> => lines((await vue.breakpoint(breakpoint)).places);
        const stopsAt = async (expected: number): Promise<void> => {
          vue.click(".buy");
          expect(await vue.pause()).toMatchObject({ breakpoint, place: { line: expected } });
          await vue.debug("resume");
        };

        vue.write("price.ts", PRICE.replace("  const rate", "  console.log(n);\n  const rate"));
        await vue.until("the new line", async () => (await at())[0] === line + 1);
        await stopsAt(line + 1);
        expect(await at()).toEqual([line + 1]);

        // The code stays the same, so the app does not load it again.
        vue.write("price.ts", `// A comment.\n// Another.\n${vue.read("price.ts")}`);
        await vue.until("the moved line", async () => (await at())[0] === line + 3);
        await stopsAt(line + 3);

        vue.write("price.ts", "export const price = (n: number): number => n;\n");
        await vue.until("the line to go", async () => (await at()).length === 0);
        expect((await vue.breakpoint(breakpoint)).note).toBeTruthy();
        vue.write("price.ts", PRICE);
        await vue.until("the line to come back", async () => (await at())[0] === line);
        await stopsAt(line);
      },
      T,
    );

    test(
      "empty lines between the blocks of a component move a breakpoint",
      async () => {
        const line = vue.line("App.vue", "total += price");
        const { breakpoint } = await vue.break("App.vue", line);
        vue.write("App.vue", vue.read("App.vue").replace("</script>\n", "</script>\n\n"));
        await vue.until("the line", async () => (await vue.breakpoint(breakpoint)).places[0]?.line === line + 1);
        vue.click(".buy");
        const { place } = await vue.pause();
        expect(place.line).toBe(line + 1);
        expect(place.outdated).toBeUndefined();
      },
      T,
    );

    test(
      "an edit during a pause leaves the running version its lines",
      async () => {
        const line = vue.line("price.ts", "const sum");
        const { breakpoint } = await vue.break("price.ts", line);
        vue.click(".buy");
        await vue.pause();

        const modules = join(vue.app.slotDir, "modules");
        const files = readdirSync(modules).filter((name) => name.includes("price.ts"));
        const module = files.find((name) => name.endsWith("price.ts.js"))!;
        vue.write("price.ts", PRICE.replace("export function", "console.log(1);\n\nexport function"));
        await vue.until("the build", async () =>
          readFileSync(join(modules, module), "utf8").includes("console.log(1)"),
        );
        // As the builder does with the oldest ones.
        for (const map of files.filter((name) => name.endsWith(".map"))) rmSync(join(modules, map));
        const { frames } = await vue.debug<{ frames: { place: Place }[] }>("stack");
        expect(frames[0]!.place).toMatchObject({ line, outdated: true });
        const source = await vue.debug<{ text: string; outdated: boolean }>("source");
        expect(source.outdated).toBe(true);
        expect(await vue.step("over")).toMatchObject({ place: { line: line + 1, outdated: true } });

        await vue.debug("resume");
        await vue.until("the new version", async () => (await vue.breakpoint(breakpoint)).places[0]?.line === line + 2);
        vue.click(".buy");
        const { place } = await vue.pause();
        expect(place.line).toBe(line + 2);
        expect(place.outdated).toBeUndefined();
      },
      T,
    );

    test(
      "without its map a file is debugged in the lines the app runs",
      async () => {
        const line = vue.line("price.ts", "const sum");
        const mapped = await vue.break("price.ts", line);
        const generated = mapped.places[0]!.generated!.line;
        const asked = await vue.break("price.ts", generated, { generated: true });
        expect(asked.places).toMatchObject([{ line, generated: { line: generated } }]);
        await vue.debug("detach");

        const modules = join(vue.app.slotDir, "modules");
        for (const name of readdirSync(modules)) {
          if (name.includes("price.ts") && name.endsWith(".map")) rmSync(join(modules, name));
        }
        const set = await vue.break("price.ts", generated);
        expect(set.places).toMatchObject([{ line: generated }]);
        expect(set.places[0]!.file).toBeUndefined();
        expect(set.places[0]!.unmapped).toBeTruthy();
        vue.click(".buy");
        expect(await vue.pause()).toMatchObject({ breakpoint: set.breakpoint, place: { line: generated } });
      },
      T,
    );
  });

  describe("of an app with a package and two files of one name", () => {
    let many: Edited;
    beforeAll(async () => {
      many = new Edited("dt-maps-packaged", PACKAGED);
      await many.start();
    }, T);
    afterEach(() => many.reset());
    afterAll(() => many.stop());

    test(
      "a step into a busy package ends behind it",
      async () => {
        const line = many.line("App.vue", "spin(60000)");
        await many.break("App.vue", line);
        many.click(".busy");
        await many.pause();
        await many.debug("step", { kind: "into" });
        expect(await many.pause()).toMatchObject({ reason: "step", function: "busy", place: { line: line + 1 } });
      },
      T,
    );

    test(
      "a path that several files end with is refused",
      async () => {
        await many.debug("enable");
        const at = (url: string) => many.debug<Breakpoint>("break", { url, line: 2 });
        await expect(at("index.ts")).rejects.toThrow("src/lib/index.ts");
        await expect(many.debug("source", { url: "index.ts" })).rejects.toThrow("src/lib/index.ts");
        const one = await at("lib/index.ts");
        expect(one.places.map((place) => place.module!.endsWith("src/lib/index.ts"))).toEqual([true]);
        many.click(".busy");
        expect(await many.pause()).toMatchObject({ breakpoint: one.breakpoint, place: one.places[0]! });
      },
      T,
    );

    test(
      "two files saved one after the other during a pause both load after it",
      async () => {
        await many.break("App.vue", many.line("App.vue", "run()"));
        many.click(".busy");
        await many.pause();
        const revision = (): string => readFileSync(join(many.app.slotDir, "changes.json"), "utf8");
        for (const [file, name] of [
          ["index.ts", "index"],
          ["lib/index.ts", "lib"],
        ] as const) {
          const before = revision();
          many.write(file, many.read(file).replace(`${name}: 1`, `${name}: 2`));
          await many.until(`the build of ${file}`, async () => revision() !== before);
        }
        await many.debug("detach");
        await many.until("both", async () => (await many.app.eval("index + lib")) === 4);
      },
      T,
    );
  });

  describe("of a Svelte app", () => {
    let svelte: Edited;
    beforeAll(async () => {
      svelte = new Edited("dt-maps-svelte", SVELTE);
      await svelte.start();
    }, T);
    afterEach(() => svelte.reset());
    afterAll(() => svelte.stop());

    test(
      "a component's script and markup stop and step in their own lines",
      async () => {
        const button = svelte.line("App.svelte", "onclick");
        const handler = await svelte.break("App.svelte", button);
        const text = await svelte.break("App.svelte", svelte.line("App.svelte", "total {total}"));
        expect(new Set(lines(handler.places))).toEqual(new Set([button]));
        svelte.click("#buy");
        expect(await svelte.pause()).toMatchObject({ breakpoint: handler.breakpoint, place: { line: button } });
        const body = svelte.line("App.svelte", "total = price");
        expect(await svelte.step("into")).toMatchObject({ function: "buy", place: { line: body } });
        expect(await svelte.step("into")).toMatchObject({ function: "price" });
        await svelte.debug("resume");
        expect(await svelte.pause()).toMatchObject({ breakpoint: text.breakpoint });
      },
      T,
    );

    test(
      "a breakpoint follows its line through a hot update",
      async () => {
        const body = svelte.line("App.svelte", "total = price");
        const { breakpoint } = await svelte.break("App.svelte", body);
        const text = SVELTE["App.svelte"].replace("  function buy", "  console.log(0);\n  function buy");
        svelte.write("App.svelte", text);
        const moved = async () => (await svelte.breakpoint(breakpoint)).places[0]?.line === body + 1;
        await svelte.until("the moved line", moved);
        svelte.click("#buy");
        expect(await svelte.pause()).toMatchObject({ breakpoint, function: "buy", place: { line: body + 1 } });
      },
      T,
    );
  });
});
