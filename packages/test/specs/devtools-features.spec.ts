import { afterAll, expect, test } from "bun:test";
import { launch } from "../src/index";
import { controls, type InspectorState } from "./_native-inspector";

const target = await launch({ app: "packages/test/fixtures/devtools-components/src/main.ts", label: "dtf-target" });
const inspector = await launch({ app: "devtools", inspector: target, label: "dtf-ui" });
const ui = controls(inspector);
const node = async (selector: string) => (await target.query(selector)).nodes[0]!.id;
const text = (selector: string): Promise<string> =>
  target.eval(`document.querySelector(${JSON.stringify(selector)}).textContent`);
const until = async (read: () => Promise<unknown>, want: unknown) => {
  const deadline = Date.now() + 8000;
  while ((await read()) !== want && Date.now() < deadline) await Bun.sleep(50);
  expect(await read()).toBe(want);
};
const component = (s: InspectorState, name: string) => s.components.names.find(([, n]) => n === name)?.[0];

afterAll(async () => {
  await inspector.close();
  await target.close();
});

test("Components shows the Vue tree, edits a prop and a Pinia value, and logs emitted events", async () => {
  await ui.wait((s) => s.rows.length > 0);
  await ui.action("panel", { panel: "Components" });
  const tree = await ui.wait((s) => s.components.framework === "vue" && component(s, "Counter") !== undefined);
  await ui.action("component", { id: component(tree, "Counter") });
  await ui.wait(
    (s) => s.components.detail?.sections.some((x) => x.id === "props" && x.values.label === '"Apples"') === true,
  );
  await ui.action("component-edit", { section: "props", path: ["label"], value: '"Pears"' });
  await until(() => text(".counter"), "Pears: 3");

  await target.send("click", { selector: ".counter" });
  await ui.wait((s) => s.components.detail?.events.includes("bump") === true);

  await ui.action("component-view", { store: "cart" });
  await ui.wait((s) => s.components.stores?.cart?.["getters.total"] === "10");
  await ui.action("component-edit", { section: "state", path: ["items"], value: "7" });
  await until(() => text(".total"), "cart 7 × 5 = 35");
  await ui.wait((s) => s.components.stores?.cart?.["getters.total"] === "35");
}, 40000);

test("Reveal component and Reveal in Elements move between the panels", async () => {
  const button = await node(".counter");
  await ui.action("panel", { panel: "Elements" });
  await ui.action("select-node", { node: button });
  await ui.action("context", { item: "Reveal component" });
  const shown = await ui.wait((s) => s.panel === "Components" && s.components.detail?.name === "Counter");
  expect(component(shown, "Counter")).toBe(shown.components.selected!);
  await ui.action("component", { id: component(shown, "App") });
  await ui.wait((s) => s.components.detail?.name === "App");
}, 30000);

test("a forced :hover restyles the element as if the pointer were on it", async () => {
  const probe = await node(".probe");
  await ui.action("panel", { panel: "Elements" });
  await ui.action("select-node", { node: probe });
  await ui.action("bar", { cls: false });
  await ui.action("force", { state: "hover" });
  await ui.wait((s) => s.edit.forced[probe]?.includes("hover") === true);
  await until(async () => (await target.send("styles", { node: probe, css: true })).css["margin-left"], "9px");
  expect(await target.eval('getComputedStyle(document.querySelector(".probe")).marginLeft')).toBe("9px");
  await ui.action("side", { side: "Computed" });
  await ui.wait((s) => s.styles?.id === probe && s.styles.css["margin-left"] === "9px");
  await ui.action("side", { side: "Styles" });
  await ui.action("force", { state: "hover" });
  await ui.wait((s) => s.edit.forced[probe] === undefined);
  await until(async () => (await target.send("styles", { node: probe, css: true })).css["margin-left"], "0px");
}, 30000);

test("an attribute added from the context menu comes off again with Ctrl+Z", async () => {
  const probe = await node(".probe");
  const attribute = async () => (await target.query('.probe[data-probe="on"]')).nodes.length;
  await ui.action("panel", { panel: "Elements" });
  await ui.action("select-node", { node: probe });
  await ui.action("context", { item: "Add attribute" });
  await ui.type('data-probe="on"');
  await ui.key("enter");
  await until(attribute, 1);
  await ui.wait((s) => s.edit.undo > 0);
  await ui.key("ctrl+z");
  await until(attribute, 0);
}, 30000);

test("an unsupported property shows as an issue that reveals its element", async () => {
  const legacy = await node(".legacy");
  await ui.action("panel", { panel: "Issues" });
  const found = await ui.wait(
    (s) => s.issues?.some((i) => i.property === "float" && i.nodes.includes(legacy)) === true,
  );
  const issue = found.issues!.find((i) => i.property === "float")!;
  expect(issue.code).toBe("SK4001");
  expect(issue.file?.endsWith("App.vue")).toBe(true);
  await ui.action("issue-reveal", { node: legacy, property: "float" });
  await ui.wait((s) => s.panel === "Elements" && s.selected === legacy);
}, 30000);

const FRAME_GAP = `(() => {
  globalThis.__gap = null;
  let n = 0, first = 0;
  const step = (t) => {
    const start = performance.now();
    while (performance.now() - start < 12) {}
    if (n === 0) first = t;
    if (++n < 25) requestAnimationFrame(step);
    else globalThis.__gap = (t - first) / 24;
  };
  requestAnimationFrame(step);
  return 0;
})()`;

async function frameGap(): Promise<number> {
  await target.eval(FRAME_GAP);
  const deadline = Date.now() + 15000;
  for (;;) {
    const gap = await target.eval("globalThis.__gap");
    if (typeof gap === "number") return gap;
    if (Date.now() > deadline) throw new Error("no frame gap measured");
    await Bun.sleep(100);
  }
}

test("CPU throttling stretches frame work and turns off again", async () => {
  const off = await frameGap();
  await ui.action("tool", { request: { cmd: "emulate", cpu: 6 } });
  await ui.wait((s) => s.emulation?.cpu === 6);
  const slow = await frameGap();
  expect(slow).toBeGreaterThan(off + 30);
  await ui.action("tool", { request: { cmd: "emulate", cpu: 1 } });
  await ui.wait((s) => s.emulation?.cpu === 1);
  expect(await frameGap()).toBeLessThan(slow - 20);
}, 60000);

test("color-scheme and reduced-motion emulation reach matchMedia and end with the inspector", async () => {
  const before = await text(".media");
  const other = before.startsWith("dark") ? "light" : "dark";
  await ui.action("tool", { request: { cmd: "emulate", feature: "prefers-color-scheme", value: other } });
  await ui.action("tool", { request: { cmd: "emulate", feature: "prefers-reduced-motion", value: "reduce" } });
  await until(() => text(".media"), `${other} reduce`);
  await ui.action("tool", { request: { cmd: "emulate", feature: "prefers-reduced-motion", value: "no-preference" } });
  await until(() => text(".media"), `${other} motion`);
  await inspector.close();
  await until(() => text(".media"), before);
}, 30000);

test("Components reads a Svelte app's tree and props and says what it cannot see", async () => {
  const app = await launch({ app: "packages/test/fixtures/svelte/src/main.ts", label: "dtf-svelte" });
  const svelte = await launch({ app: "devtools", inspector: app, label: "dtf-svelte-ui" });
  try {
    const sui = controls(svelte);
    await sui.wait((s) => s.rows.length > 0);
    await sui.action("panel", { panel: "Components" });
    const s = await sui.wait((x) => x.components.framework === "svelte" && component(x, "App") !== undefined);
    await sui.action("component", { id: component(s, "App") });
    const d = await sui.wait((x) => x.components.detail?.name === "App");
    expect(d.components.detail!.sections.find((x) => x.id === "props")?.values.title).toBe('"Svelte"');
    expect(d.components.detail!.notes).toBeGreaterThan(0);
  } finally {
    await svelte.close();
    await app.close();
  }
}, 60000);
