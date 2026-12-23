// Breakpoints at elements: script stops before it changes one, set by a client and in the inspector.

import { afterAll, afterEach, beforeAll, describe, expect, test } from "bun:test";
import { join } from "node:path";
import { launch, LINUX, REPO, type SkApp } from "../src/index";
import { Client } from "./_debug-client";
import { EditedApp } from "./_edited-app";
import { controls } from "./_native-inspector";

const T = 60_000;

const app = new EditedApp("dt-dom", {
  "main.ts": `import { createApp } from "vue";
import App from "./App.vue";

createApp(App).mount();
`,
  "direct.ts": `export function label(text: string): string {
  const box = document.querySelector(".box")!;
  box.setAttribute("title", text);
  const after = box.getAttribute("title");
  return String(after);
}

export function clear(): void {
  document.querySelector(".box")!.remove();
}
`,
  "App.vue": `<script setup lang="ts">
import { ref } from "vue";
import { clear, label } from "./direct";

const n = ref(1);
const open = ref(true);
const items = ref(["a", "b"]);
const said = ref("");
</script>

<template>
  <main id="page">
    <button class="more" @click="n++">More</button>
    <button class="add" @click="items.push('c')">Add</button>
    <button class="turn" @click="items.reverse()">Turn</button>
    <button class="hide" @click="open = false">Hide</button>
    <button class="show" @click="open = true">Show</button>
    <button class="label" @click="said = label('one')">Label</button>
    <button class="clear" @click="clear()">Clear</button>
    <p class="count" :data-n="n">{{ n }}</p>
    <ul class="list"><li v-for="item in items" :key="item">{{ item }}</li></ul>
    <section v-if="open" class="panel"><b class="deep">Deep</b></section>
    <div class="box">Box</div>
    <i class="said">{{ said }}</i>
  </main>
</template>
`,
});

const text = (selector: string) => app.app.locator(selector).textContent();
const node = async (selector: string): Promise<number> => (await app.app.send("query", { selector })).nodes[0].id;
const ctl = async (...args: string[]): Promise<string> => {
  const child = Bun.spawn(
    [process.execPath, join(REPO, "packages/cli/devtools/ctl.ts"), "--dist", app.app.slotDir, ...args],
    { stdout: "pipe", stderr: "pipe", windowsHide: true },
  );
  const [out, errors, code] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  if (code !== 0) throw new Error(`ctl ${args.join(" ")}: ${out}${errors}`);
  return out;
};

describe.skipIf(LINUX)("a breakpoint at an element", () => {
  let client: Client;
  beforeAll(() => app.start(), T);
  afterAll(() => app.stop());
  afterEach(async () => {
    client.close();
    await ctl("debug", "detach");
    await app.until("the detach", async () => !(await app.app.send("debug", { op: "status" })).attached);
  });
  const connect = () => (client = new Client(app.app));

  test(
    "stops before the children change, and not for what stays the same",
    async () => {
      const c = connect();
      const set = await c.debug("break", { selector: ".count", on: "children" });
      expect(set).toMatchObject({ node: await node(".count"), label: "p.count", on: "children" });
      // The same one twice is one.
      expect((await c.debug("break", { node: set.node, on: "children" })).breakpoint).toBe(set.breakpoint);
      app.click(".more");
      const paused = await c.pause();
      expect(paused).toMatchObject({ reason: "dom", breakpoint: set.breakpoint, dom: { label: "p.count" } });
      const seen = await c.debug("eval", { expression: `document.querySelector(".count").textContent` });
      expect(seen.result.text).toBe("1");
      await c.debug("resume");
      await app.until("the change", async () => (await text(".count")) === "2");

      const list = await c.debug("break", { selector: ".list", on: "children" });
      app.click(".add");
      expect(await c.pause()).toMatchObject({ breakpoint: list.breakpoint });
      await c.debug("resume");
      await c.debug("unbreak");
      app.click(".more");
      await app.until("the app to go on", async () => (await text(".count")) === "3");
    },
    T,
  );

  test(
    "an attribute stops in the app's function that sets it, where a step goes on",
    async () => {
      const c = connect();
      const set = await c.debug("break", { selector: ".box", on: "attributes" });
      app.click(".label");
      const line = app.line("direct.ts", "setAttribute");
      const paused = await c.pause();
      expect(paused).toMatchObject({ breakpoint: set.breakpoint, attribute: "title", function: "label" });
      expect(paused.place).toMatchObject({ module: expect.stringMatching(/direct\.ts$/), line });
      const { frames, selected } = await c.debug("stack");
      expect(frames[selected].function).toBe("label");
      const { scopes } = await c.debug("scopes");
      expect(JSON.stringify(scopes)).toContain(`"text":"one"`);
      await c.debug("step", { kind: "over" });
      expect((await c.pause()).place.line).toBe(line + 1);
      await c.debug("resume");
      await app.until("the change", async () => (await text(".said")) === "one");
      // It has that title now.
      app.click(".label");
      expect((await c.debug("wait", { timeoutMs: 400 })).paused).toBeNull();
    },
    T,
  );

  test(
    "the removal of an element is that of what it is in, and none is a move",
    async () => {
      const c = connect();
      const item = await c.debug("break", { selector: ".list li:first-child", on: "removal" });
      app.click(".turn");
      expect((await c.debug("wait", { timeoutMs: 400 })).paused).toBeNull();
      const deep = await c.debug("break", { selector: ".deep", on: "removal" });
      app.click(".hide");
      expect(await c.pause()).toMatchObject({ breakpoint: deep.breakpoint });
      await c.debug("resume");
      // Its number may be that of another element next.
      const state = await app.until("the note", async () => {
        const state = await c.debug("status");
        return (
          state.domBreakpoints.find((b: { breakpoint: number }) => b.breakpoint === deep.breakpoint)?.note && state
        );
      });
      expect(state.domBreakpoints[0]).toMatchObject({ breakpoint: item.breakpoint });
      expect(state.domBreakpoints[0].note).toBeUndefined();
      app.click(".show");
      await app.until("the panel", async () => (await app.app.send("query", { selector: ".deep" })).nodes.length === 1);
      app.click(".hide");
      expect((await c.debug("wait", { timeoutMs: 400 })).paused).toBeNull();
    },
    T,
  );

  test(
    "`sk ctl debug` sets, lists and removes one",
    async () => {
      connect();
      const id = await node(".box");
      expect(await ctl("debug", "break", ".box", "--on", "removal")).toContain(`div.box (node ${id})`);
      app.click(".clear");
      expect(await ctl("debug", "wait")).toContain("removal of div.box");
      expect(await ctl("debug", "eval", `document.querySelector(".box").textContent`)).toContain("Box");
      await ctl("debug", "resume");
      await ctl("debug", "detach");
      expect((await client.debug("status")).domBreakpoints).toEqual([]);
    },
    T,
  );

  test(
    "the menu of an element in the inspector sets one, and Sources lists it",
    async () => {
      connect();
      const inspector: SkApp = await launch({ app: "devtools", inspector: app.app });
      try {
        const ui = controls(inspector);
        await ui.wait((s) => s.rows.length > 0);
        const id = await node(".count");
        await ui.action("select-node", { node: id });
        await ui.wait((s) => s.selected === id && s.edit.context.includes("Break on attribute changes"));
        await ui.action("context", { item: "Break on attribute changes" });
        const listed = await ui.wait((s) => s.sources.elements.some((e) => e.set));
        expect(listed.sources.elements).toMatchObject([{ node: id, on: "attributes", label: "p.count" }]);
        expect(listed.edit.context).toContain("Do not break on attribute changes");
        app.click(".more");
        await ui.wait((s) => s.sources.paused?.reason === "dom");
        await ui.key("f8");
        await ui.wait((s) => !s.sources.paused);
        await ui.action("context", { item: "Do not break on attribute changes" });
        // Nothing is left that needs the debugger.
        await ui.wait((s) => !s.sources.elements.length && !s.sources.on);
      } finally {
        await inspector.close();
      }
    },
    T,
  );
});
