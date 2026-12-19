import { afterAll, expect, test } from "bun:test";
import { launch } from "../src/index";
import { controls } from "./_native-inspector";

const target = await launch({ app: "hello", label: "dt-target" });
const inspector = await launch({ app: "devtools", inspector: target, label: "dt-ui" });
const ui = controls(inspector);
const mark = (await target.query(".mark")).nodes[0]!.id;

afterAll(async () => {
  await inspector.close();
  await target.close();
});

test("native shell connects, paints the target and reports startup marks", async () => {
  const s = await ui.wait((s) => s.rows.length > 0 && s.timing.treePaint > 0 && s.pid === target.pid);
  expect(s.protocol).toBe(2);
  expect(s.panel).toBe("Elements");
  expect(s.timing.treePaint).toBeGreaterThanOrEqual(s.timing.treeReceived);
  expect(s.timing.treeReceived).toBeGreaterThanOrEqual(s.timing.connected);
  expect((await inspector.send("perf")).inspectorMs).toEqual(s.timing);
  expect((await inspector.send("windows")).windows[0].title).toBe("Skathi devtools");
  await ui.key("F12");
  expect((await inspector.send("windows")).inspectors).toEqual([]);
}, 40000);

test("search reveals a lazy node and tracks its rules, path, live classes and style edits", async () => {
  await ui.key("ctrl+f");
  await ui.type(".mark");
  const selected = await ui.wait((s) => s.matches.includes(mark) && s.rules?.id === mark);
  expect(selected.path.at(-1)).toBe(mark);
  expect(selected.rules?.rules.length).toBeGreaterThan(0);
  await ui.key("ctrl+shift+p");
  expect((await ui.key("escape")).search).toBe(true);
  expect((await ui.key("escape")).search).toBe(false);
  await target.eval('document.querySelector(".mark").classList.add("native-probe"); 0');
  await ui.wait((s) => s.rows.some((r) => r.id === mark && r.label.includes("native-probe")));
  const rule = selected.rules!.rules.find((r) => r.declarations.some((d) => d.property === "margin-left"))!;
  const index = rule.declarations.findIndex((d) => d.property === "margin-left");
  const toggle = () => ui.action("style-toggle", { rule: rule.order, index });
  await toggle();
  await ui.wait((s) => !!s.rules?.rules.find((r) => r.order === rule.order)?.declarations[index]?.disabled);
  await toggle();
  await ui.wait((s) => s.rules?.rules.some((r) => r.order === rule.order && !r.declarations[index]?.disabled) === true);
  const before = (await target.query(".mark")).nodes[0]!.bounds!.x;
  await ui.palette("Add declaration");
  await ui.type("margin-left: 41px");
  await ui.key("enter");
  const deadline = Date.now() + 6000;
  while ((await target.query(".mark")).nodes[0]!.bounds!.x === before && Date.now() < deadline) await Bun.sleep(50);
  expect((await target.query(".mark")).nodes[0]!.bounds!.x).toBeGreaterThan(before);
  await ui.action("side", { side: "Computed" });
  await ui.wait((s) => s.styles?.css["margin-left"] === "41px");
  expect((await ui.action("side", { side: "Box model" })).side).toBe("Box model");
  await ui.action("side", { side: "Styles" });
}, 40000);

test("pick mode follows the target's chosen node", async () => {
  await ui.key("ctrl+shift+c");
  const deadline = Date.now() + 6000;
  while (!(await target.send("pick", { op: "status" })).active) {
    if (Date.now() > deadline) throw new Error("The inspector did not arm the picker");
    await Bun.sleep(50);
  }
  await target.send("mouse", { kind: "move", selector: ".mark" });
  await target.send("mouse", { kind: "down", selector: ".mark" });
  await target.send("mouse", { kind: "up", selector: ".mark" });
  const result = await target.send("pick", { op: "status" });
  await ui.wait((s) => !s.pick && s.selected === result.node.id);
}, 40000);

test("drawer shares logs, evaluation history and $0 completion with Console", async () => {
  await ui.action("select-node", { node: mark });
  expect((await ui.key("ctrl+`")).drawer).toBe(true);
  await ui.type("$0.__skId");
  await ui.key("enter");
  await ui.wait((s) => s.lines.some((l) => l.kind === "result" && l.text === String(mark)));
  await ui.key("ctrl+2");
  expect((await ui.key("up")).input).toBe("$0.__skId");
  await ui.key("down");
  await ui.type("$0.getAttr");
  await ui.key("tab");
  const completed = await ui.wait((s) => s.items.includes("getAttribute"));
  expect(completed.popovers).toContain("Completion");
  await ui.key("escape");
  await target.eval('console.warn("%cprobe%c object","color:#0099ff","",{test:42}); 0');
  const logged = await ui.wait((s) => s.lines.some((l) => l.text.includes("probe object")));
  expect(logged.lines.find((l) => l.text.includes("probe object"))?.styles?.[0]?.css).toContain("#0099ff");
  expect((await ui.key("ctrl+l")).lines).toEqual([]);
}, 40000);

test("the app can turn off devtools with the native inspector attached", async () => {
  const app = await launch({ app: "packages/test/fixtures/devtools-on/src/main.ts", label: "dt-switch" });
  try {
    const view = await launch({ app: "devtools", inspector: app });
    try {
      const control = controls(view);
      await control.wait((s) => s.pid === app.pid && s.rows.length > 0);
      await app.eval("__SK_TEST_DEVTOOLS__.disable()");
      await control.wait((s) => s.disabled);
    } finally {
      await view.close();
    }
  } finally {
    await app.close();
  }
}, 60000);
