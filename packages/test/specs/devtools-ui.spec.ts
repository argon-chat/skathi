import { afterAll, expect, test } from "bun:test";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { launch, WINDOWS } from "../src/index";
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

test("Styles gives each rule room for its declarations when the list overflows", async () => {
  await target.eval(`(() => {
    const sheet = document.createElement("style");
    const probe = document.createElement("div");
    probe.id = "style-probe";
    for (let i = 0; i < 12; i++) {
      probe.classList.add("probe-" + i);
      sheet.textContent += ".probe-" + i + " { width: 1px; height: 1px; color: red; opacity: 0.5; }";
    }
    document.head.appendChild(sheet);
    document.body.appendChild(probe);
  })()`);
  const node = (await target.query("#style-probe")).nodes[0]!.id;
  await ui.action("select-node", { node });
  const s = await ui.wait((s) => s.rules?.id === node && s.styleHeights.length >= 13);
  const rules = s.rules!.rules.toReversed().slice(0, 12);
  expect(rules).toHaveLength(12);
  for (const [i, rule] of rules.entries()) {
    expect(rule.selector).toStartWith(".probe-");
    expect(rule.declarations).toHaveLength(4);
    // The first card is element.style. Each rule needs its header and all 20 px declaration rows.
    expect(s.styleHeights[i + 1]).toBeGreaterThanOrEqual(20 * (1 + rule.declarations.length));
  }
}, 40000);

test("text and comment nodes read as Chrome shows them, and selecting one shows its element's styles", async () => {
  await target.eval(
    'const d = document.createElement("div"); d.id = "text-probe"; const s = document.createElement("span"); ' +
      's.textContent = "inline label"; d.appendChild(document.createTextNode("Lead text ")); d.appendChild(s); ' +
      'd.appendChild(document.createTextNode("   ")); d.appendChild(document.createComment("probe")); ' +
      'd.appendChild(document.createTextNode(" tail")); document.body.appendChild(d); 0',
  );
  const probe = (await target.query("#text-probe")).nodes[0]!.id;
  await ui.action("panel", { panel: "Elements" });
  await ui.action("select-node", { node: probe });
  await ui.key("right");
  const below = (s: { rows: { id: number; kind: string; text: string; depth: number }[] }) => {
    const at = s.rows.findIndex((r) => r.id === probe);
    const depth = s.rows[at]!.depth;
    const rest = s.rows.slice(at + 1);
    const end = rest.findIndex((r) => r.depth <= depth);
    return (end < 0 ? rest : rest.slice(0, end)).map((r) => [r.kind, r.kind === "element" ? "" : r.text.trim()]);
  };
  const plain = await ui.wait((s) => below(s).length === 3);
  expect(below(plain)).toEqual([
    ["text", "Lead text"],
    ["element", ""],
    ["text", "tail"],
  ]);
  const lead = plain.rows.find((r) => r.kind === "text" && r.text.trim() === "Lead text")!.id;
  await ui.action("select-node", { node: lead });
  const borrowed = await ui.wait((s) => s.selected === lead && s.styles?.id === probe);
  expect(borrowed.errors[0]).toBeNull();
  const shown = await ui.palette("Show internal nodes");
  expect(shown.settings.internal).toBe(true);
  expect(below(await ui.wait((s) => below(s).length === 5))).toContainEqual(["anchor", "probe"]);
  expect((await ui.palette("Show internal nodes")).settings.internal).toBe(false);
}, 40000);

test("a recording and the keep-awake setting hold the app awake until they end", async () => {
  const holds = async () => ((await target.send("awake")) as { holds: string[] }).holds;
  const until = async (want: (h: string[]) => boolean) => {
    const deadline = Date.now() + 6000;
    while (!want(await holds())) {
      if (Date.now() > deadline) throw new Error(`awake holds stayed ${JSON.stringify(await holds())}`);
      await Bun.sleep(50);
    }
  };
  expect(await holds()).toEqual([]);
  await ui.action("tool", { request: { cmd: "trace", op: "recording-start" } });
  await ui.wait((s) => s.tools.data.trace?.recording === true);
  expect(await holds()).toEqual(["recording"]);
  await ui.action("tool", { request: { cmd: "trace", op: "recording-stop" } });
  await ui.wait((s) => s.tools.data.trace?.recording === false);
  expect(await holds()).toEqual([]);

  expect((await ui.palette("Keep the app awake")).settings.awake).toBe(true);
  await until((h) => h.includes("setting"));
  const saved = join(inspector.slotDir, "devtools-settings.json");
  expect(JSON.parse(readFileSync(saved, "utf8")).keepAwake).toBe(true);
  await ui.palette("Keep the app awake");
  await until((h) => h.length === 0);

  const restart = join(inspector.slotDir, "restart-settings.json");
  writeFileSync(restart, JSON.stringify({ keepAwake: true }));
  const restarted = await launch({
    app: "devtools",
    inspector: target,
    label: "dt-awake",
    env: { SK_DEVTOOLS_SETTINGS: restart },
  });
  try {
    expect((await controls(restarted).wait((s) => s.pid === target.pid)).settings.awake).toBe(true);
    await until((h) => h.includes("setting"));
  } finally {
    await restarted.close();
  }
  await until((h) => h.length === 0);
}, 60000);

test("Dialogs explains scripted dialogs instead of failing when the app runs real ones", async () => {
  const app = await launch({ app: "hello", label: "dt-dialogs", env: { SK_DIALOGS: "system" } });
  try {
    const view = await launch({ app: "devtools", inspector: app, label: "dt-dialogs-ui" });
    try {
      const control = controls(view);
      await control.wait((s) => s.pid === app.pid);
      await control.action("panel", { panel: "Application" });
      await control.action("section", { section: "Dialogs" });
      const s = await control.wait((s) => !!s.tools.data.dialog);
      expect((s.tools.data.dialog as { unavailable: string }).unavailable).toContain("SK_DIALOGS=scripted");
      expect(s.errors[5]).toBeNull();
    } finally {
      await view.close();
    }
  } finally {
    await app.close();
  }
}, 60000);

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

test("console input runs on Enter, breaks lines on Shift+Enter and walks history with real keystrokes", async () => {
  const press = (key: string) => ui.action("keystroke", { key });
  await ui.key("ctrl+2");
  await ui.type("replace me");
  await press("ctrl+a");
  expect((await ui.type("6 *")).input).toBe("6 *");
  await press("shift+enter");
  await ui.wait((s) => s.input === "6 *\n");
  await ui.type("7");
  await press("enter");
  await ui.wait((s) => s.input === "" && s.lines.some((l) => l.kind === "result" && l.text === "42"));
  await ui.type("draft");
  await press("up");
  await ui.wait((s) => s.input === "6 *\n7");
  await press("down");
  await ui.wait((s) => s.input === "draft");
  await press("ctrl+a");
  await ui.type("document.bo");
  await press("ctrl+space");
  await ui.wait((s) => s.popovers.includes("Completion") && s.items.includes("body"));
  await press("escape");
  await ui.wait((s) => !s.popovers.includes("Completion") && s.input === "document.bo");
  await press("ctrl+a");
  await ui.type("({ answer: { value: 42 } })");
  await press("enter");
  const object = await ui.wait(
    (s) => s.input === "" && s.lines.some((l) => l.kind === "result" && l.text.startsWith("{")),
  );
  const seq = object.lines.findLast((l) => l.kind === "result")!.seq;
  expect((await ui.action("object", { path: `log/${seq}/0` })).objects).toContain(`log/${seq}/0`);
}, 40000);

test.skipIf(!WINDOWS)(
  "title bar drags and maximises while its controls stay clickable",
  async () => {
    const width: number = (await inspector.send("windows")).windows[0].viewport.w;
    const area = async (x: number, y: number) =>
      ((await inspector.send("ui-action", { action: "hit-test", x, y })) as { area: string | null }).area;
    expect(await area(width / 2, 18)).toBe("Drag");
    expect(await area(60, 18)).toBe("Drag");
    expect(await area(200, 18)).toBe("NoDrag");
    expect(await area(width - 165, 18)).toBe("NoDrag");
    expect(await area(width - 115, 18)).toBe("Min");
    expect(await area(width - 69, 18)).toBe("Max");
    expect(await area(width - 23, 18)).toBe("Close");
    expect(await area(width / 2, 52)).toBeNull();
  },
  20000,
);

test("the console keeps its place across tabs, and a drag selects its text", async () => {
  await target.eval('for (let i = 0; i < 80; i++) console.log("place " + i); 0');
  await ui.action("panel", { panel: "Console" });
  const end = await ui.wait((s) => s.lines.some((l) => l.text === "place 79") && (s.scroll.logs?.maxY ?? 0) > 400);
  expect(end.scroll.logs!.y).toBe(end.scroll.logs!.maxY);
  const at = (text: string): Promise<{ x: number; y: number; h: number }> =>
    inspector.send("ui-action", { action: "locate", text });
  const from = await at("place 70");
  const to = await at("place 72");
  await ui.action("mouse", { op: "down", x: from.x + 1, y: from.y + from.h / 2 });
  await ui.action("mouse", { op: "move", x: to.x + 400, y: to.y + to.h / 2, pressed: true });
  await ui.action("mouse", { op: "up", x: to.x + 400, y: to.y + to.h / 2 });
  await ui.wait((s) => s.selection === "place 70\nplace 71\nplace 72");
  await ui.action("scroll", { area: "logs", y: 120 });
  await ui.action("panel", { panel: "Memory" });
  await ui.action("panel", { panel: "Console" });
  expect((await ui.state()).scroll.logs!.y).toBe(120);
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
