// The Sources panel of the real inspector on a real app, with the builder of `sk dev` watching it.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { launch, LINUX, type SkApp } from "../src/index";
import { EditedApp } from "./_edited-app";
import { controls, type InspectorState } from "./_native-inspector";

const T = 60_000;

const CART = `import { price } from "./lib/price";

export const log: string[] = [];

export async function checkout(count: number): Promise<number> {
  const order = { item: "Pears", count, tags: ["new", "ripe"] };
  const total = await price(order.count);
  log.push(\`paid \${total}\`);
  return total;
}
`;
const PRICE = `const later = () => new Promise<void>((done) => setTimeout(done, 5));

export async function price(n: number): Promise<number> {
  await later();
  const each = 3;
  return n * each;
}

export function refund(): never {
  throw new Error("nothing to refund");
}
`;

const app = new EditedApp("dt-sources", {
  "main.ts": `import { createApp } from "vue";
import App from "./App.vue";

createApp(App).mount();
`,
  "App.vue": `<script setup lang="ts">
import { checkout, log } from "./cart";
import { refund } from "./lib/price";

let worker: Worker | undefined;
function ask(): void {
  worker ??= new Worker(new URL("./lib/tax.worker.ts", import.meta.url), { type: "module", name: "tax" });
  worker.onmessage = (event: MessageEvent<number>) => log.push(\`tax \${event.data}\`);
  worker.postMessage(20);
}
Object.assign(globalThis, { log });
</script>

<template>
  <button class="buy" @click="checkout(2)">Buy</button>
  <button class="refund" @click="refund()">Refund</button>
  <button class="tax" @click="ask()">Tax</button>
</template>
`,
  "lib/tax.worker.ts": `import { price } from "./price";

self.onmessage = async (event: MessageEvent<number>) => {
  self.postMessage(await price(event.data));
};
`,
  "cart.ts": CART,
  "lib/price.ts": PRICE,
});

type Ui = ReturnType<typeof controls>;
type Sources = InspectorState["sources"];

let inspector: SkApp;
let ui: Ui;
const file = (s: Sources, end: string) => s.files.find((f) => f.endsWith(`src/${end}`))!;
const wait = (condition: (s: Sources) => boolean) => ui.wait((s) => condition(s.sources)).then((s) => s.sources);
const act = (op: string, more = {}) => ui.action("sources", { op, ...more }).then((s) => s.sources);
const text = (s: Sources, name: string) => s.values.find((v) => v.name === name)?.text;
const open = async (end: string) => {
  const wanted = file((await ui.state()).sources, end);
  await act("open", { file: wanted });
  return wait((s) => s.open?.file === wanted && s.open.shown);
};
/** Sets a breakpoint and waits for the app to have it. */
const stopAt = async (line: number) => {
  await act("toggle", { line });
  await wait((s) => s.breakpoints.some((b) => b.shown === line && b.set));
};
const clear = async (line: number) => {
  await act("toggle", { line });
  await wait((s) => !s.breakpoints.some((b) => b.shown === line));
};

describe("the Sources panel", () => {
  beforeAll(async () => {
    await app.start();
    inspector = await launch({ app: "devtools", inspector: app.app });
    ui = controls(inspector);
    await ui.wait((s) => s.rows.length > 0);
    await ui.key("ctrl+9");
  }, T);
  afterAll(async () => {
    await inspector?.close();
    await app.stop();
  });

  test(
    "lists the app's own files and opens one by name",
    async () => {
      const s = await wait((s) => s.files.length > 0);
      expect(s.files.map((f) => f.slice(f.indexOf("src/")))).toEqual([
        "src/App.vue",
        "src/cart.ts",
        "src/lib/price.ts",
        "src/lib/tax.worker.ts",
        "src/main.ts",
      ]);
      await ui.key("ctrl+p");
      expect((await ui.type("pric")).items).toEqual(["lib/price.ts"]);
      await ui.key("enter");
      const opened = await wait((s) => s.open?.file === file(s, "lib/price.ts") && s.open.shown);
      expect(opened.open!.lines).toBe(PRICE.split("\n").length);
      // Reading sources does not turn the debugger on.
      expect(opened.on).toBe(false);
    },
    T,
  );

  test.skipIf(!LINUX)("shows sources where nothing can be debugged", async () => {
    await open("cart.ts");
    const s = await act("toggle", { line: 6 });
    expect(s).toMatchObject({ available: false, breakpoints: [] });
  });

  test(
    "a frame of an error in the console opens its line",
    async () => {
      await open("cart.ts");
      app.click(".refund");
      const failed = (s: InspectorState) =>
        s.lines.find((l) => l.text.includes("nothing to refund") && s.console.lines[l.seq]?.stack?.[0]?.url);
      const line = failed(await ui.wait((s) => !!failed(s)))!;
      await ui.action("panel", { panel: "Console" });
      const shown = await ui.action("log", { op: "show", seq: line.seq, frame: 0 });
      expect(shown.panel).toBe("Sources");
      const s = await wait((s) => s.open?.file === file(s, "lib/price.ts") && s.open.shown);
      expect(s.found).toBe(app.line("lib/price.ts", "nothing to refund"));
    },
    T,
  );

  // Nothing pauses on Linux.
  describe.skipIf(LINUX)("debugs the window", () => {
    test(
      "stops, shows the calls and values, steps and goes on",
      async () => {
        await open("lib/price.ts");
        await stopAt(5);
        app.click(".buy");
        let s = await wait((s) => s.values.length > 0 && s.awaiting.length > 0);
        expect(s.paused).toMatchObject({ reason: "breakpoint", function: "price", at: { line: 5 } });
        expect(s.marked).toBe(5);
        expect(s.awaiting[0]).toMatchObject({ function: "checkout", at: { line: 7 } });
        expect(text(s, "n")).toBe("2");
        expect(text(s, "each")).toBe("not declared yet");

        await ui.key("f10");
        s = await wait((s) => s.marked === 6 && text(s, "each") === "3");

        // An evaluation runs in the frame, from the Console.
        await ui.action("panel", { panel: "Console" });
        await ui.type("n + each");
        await ui.key("enter");
        const answered = await ui.wait((s) => s.lines.some((l) => l.kind === "result"));
        expect(answered.lines.findLast((l) => l.kind === "result")!.text).toBe("5");

        await ui.action("panel", { panel: "Sources" });
        await clear(5);
        await ui.key("f8");
        // Nothing is left to stop at, so the app runs at full speed again.
        await wait((s) => !s.paused && !s.on);
      },
      T,
    );

    test(
      "expands objects, and keeps them open at the next stop",
      async () => {
        await open("cart.ts");
        await stopAt(7);
        app.click(".buy");
        let s = await wait((s) => text(s, "order") !== undefined);
        const order = s.values.find((v) => v.name === "order")!;
        await act("flip", { path: order.path });
        s = await wait((s) => text(s, "tags") === "Array(2)");
        expect(text(s, "item")).toBe('"Pears"');
        await act("flip", { path: s.values.find((v) => v.name === "tags")!.path });
        await wait((s) => text(s, "1") === '"ripe"');
        await ui.key("f10");
        s = await wait((s) => s.marked === 8 && text(s, "1") === '"ripe"');
        expect(text(s, "total")).toBe("6");
        await clear(7);
        await ui.key("f8");
        await wait((s) => !s.paused);
      },
      T,
    );

    test(
      "a condition decides, and a logpoint prints without stopping",
      async () => {
        await open("cart.ts");
        const edit = async (line: number, log: boolean, code: string) => {
          await act("edit", { line, log });
          await ui.type(code);
          await ui.key("enter");
          return wait((s) => s.breakpoints.some((b) => b.set && (b.condition ?? b.log) === code));
        };
        await edit(8, false, "total > 100");
        await edit(9, true, '"total is", total');
        app.click(".buy");
        await ui.wait((s) => s.lines.some((l) => l.text.includes("total is 6")));
        expect((await ui.state()).sources.paused).toBeNull();

        await edit(8, false, "total.missing()");
        app.click(".buy");
        const failed = await wait((s) => !!s.breakpoints.find((b) => b.shown === 8)?.problem);
        expect(failed.paused).toBeNull();
        await clear(8);
        await clear(9);
      },
      T,
    );

    test(
      "the other panels say what waits, and catch up after the resume",
      async () => {
        await open("cart.ts");
        await stopAt(8);
        app.click(".buy");
        await wait((s) => !!s.paused);
        await ui.action("panel", { panel: "Application" });
        await ui.action("section", { section: "Local storage" });
        await Bun.sleep(100);
        const during = await ui.state();
        expect(during.errors.filter(Boolean)).toEqual([]);
        expect(during.tools.data.local?.entries).toBeUndefined();
        await ui.key("f8");
        await ui.wait((s) => !s.sources.paused && Array.isArray(s.tools.data.local?.entries));
        await ui.action("panel", { panel: "Sources" });
        await clear(8);
      },
      T,
    );

    test(
      "watches have the values of the selected call, and run only in a pause",
      async () => {
        const watch = async (code: string) => {
          await act("watch");
          await ui.type(code);
          await ui.key("enter");
        };
        const counter = "globalThis.watched = (globalThis.watched ?? 0) + 1";
        const watched = (): Promise<number | null> => app.app.eval("globalThis.watched ?? null");
        await open("lib/price.ts");
        await watch("n");
        await watch("order.tags");
        await watch(counter);
        await Bun.sleep(100);
        expect(await watched()).toBeNull();

        const value = (s: Sources, i: number) => s.watches[i]?.values[0]?.text;
        await stopAt(4);
        app.click(".buy");
        let s = await wait((s) => value(s, 0) === "2" && !!s.watches[1]?.error);
        await act("frame", { frame: s.frames.find((f) => f.function === "checkout")!.frame });
        s = await wait((s) => value(s, 1) === "Array(2)" && !!s.watches[0]?.error);
        await act("flip", { path: s.watches[1]!.values[0]!.path });
        await wait((s) => s.watches[1]!.values.some((v) => v.text === '"ripe"'));

        // One that never ends does not hold the app.
        await watch("(() => { for (;;); })()");
        await wait((s) => !!s.watches[3]?.error);
        await act("unwatch", { expression: "(() => { for (;;); })()" });
        await act("unwatch", { expression: counter });
        await open("lib/price.ts");
        await clear(4);
        await ui.key("f8");
        await wait((s) => !s.paused);
        const before = await watched();
        app.click(".buy");
        await Bun.sleep(100);
        expect(await watched()).toBe(before);
      },
      T,
    );

    test(
      "shows the worker that pauses while the window goes on, and either when both do",
      async () => {
        await open("lib/price.ts");
        await stopAt(5);
        app.click(".tax");
        let s = await wait((s) => s.context !== "main" && text(s, "n") === "20");
        const worker = s.context;
        expect(s.contexts).toMatchObject([
          { context: "main", paused: false },
          { context: worker, paused: true, unavailable: null },
        ]);
        expect(s.paused).toMatchObject({ function: "price", at: { file: file(s, "lib/price.ts"), line: 5 } });
        expect(s.marked).toBe(5);
        expect(s.awaiting[0]?.at).toMatchObject({ file: file(s, "lib/tax.worker.ts"), line: 4 });
        await ui.key("f10");
        await wait((s) => s.marked === 6 && text(s, "each") === "3");
        const log = (): Promise<string[]> => app.app.eval("log.slice(-1)");
        expect(await log()).not.toEqual(["tax 60"]);

        // The window stops too, and the worker stays on screen until it is over or a person asks.
        app.click(".buy");
        s = await wait((s) => s.contexts.every((c) => c.paused));
        expect([s.context, text(s, "n")]).toEqual([worker, "20"]);
        // A watch without an end holds up neither of them, also not the one that is left meanwhile.
        const endless = "(() => { for (;;); })()";
        await act("watch");
        await ui.type(endless);
        await ui.key("enter");
        await act("context", { name: "main" });
        await wait((s) => s.context === "main" && text(s, "n") === "2" && !!s.watches.at(-1)?.error);
        await act("unwatch", { expression: endless });
        await ui.key("f8");
        await wait((s) => s.context === worker && text(s, "n") === "20" && !s.contexts[0]!.paused);
        await act("watch");
        await ui.type(endless);
        await ui.key("enter");
        await wait((s) => s.context === worker && !!s.watches.at(-1)?.error);
        await act("unwatch", { expression: endless });
        await clear(5);
        await ui.key("f8");
        await wait((s) => !s.paused && !s.on);
        await app.until("the worker's answer", async () => (await log())[0] === "tax 60");
      },
      T,
    );

    test(
      "a hot update keeps the open file and moves the breakpoint",
      async () => {
        await open("cart.ts");
        await stopAt(8);
        app.write("cart.ts", CART.replace("  const total", "  // one more line\n  const total"));
        const s = await wait((s) => s.open?.lines === CART.split("\n").length + 1 && !s.open.outdated);
        expect(s.open!.file).toBe(file(s, "cart.ts"));
        await wait((s) => s.breakpoints.length === 1 && s.breakpoints[0]!.shown === 9);
        app.click(".buy");
        await wait((s) => s.marked === 9);
        await ui.key("f8");
        await wait((s) => !s.paused);
      },
      T,
    );

    test(
      "breakpoints and watches return with the next inspector",
      async () => {
        const settings = join(inspector.slotDir, "devtools-settings.json");
        const saved = JSON.parse(readFileSync(join(inspector.slotDir, "breakpoints.json"), "utf8"));
        expect(Object.values(saved)).toMatchObject([
          { breakpoints: [{ line: 9, on: true }], watches: ["n", "order.tags"] },
        ]);
        const again = await launch({
          app: "devtools",
          inspector: app.app,
          label: "dt-sources-again",
          env: { SK_DEVTOOLS_SETTINGS: settings },
        });
        try {
          const other = controls(again);
          const s = await other.wait((s) => s.sources.breakpoints[0]?.set === true);
          expect(s.sources.breakpoints).toMatchObject([{ shown: 9 }]);
          expect(s.sources.watches.map((w) => w.expression)).toEqual(["n", "order.tags"]);
        } finally {
          await again.close();
        }
      },
      T,
    );
  });
});
