import { afterAll, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { ARTIFACTS_DIR, launch } from "../src/index";
import { controls, type InspectorState } from "./_native-inspector";

const ROOT = resolve(import.meta.dir, "..", "fixtures", "devtools-console", "src");
const target = await launch({ app: "packages/test/fixtures/devtools-console/src/main.ts", label: "dt-console" });
const inspector = await launch({ app: "devtools", inspector: target, label: "dt-console-ui" });
const ui = controls(inspector);

afterAll(async () => {
  await inspector.close();
  await target.close();
});

/** Where the editor is sent for the line of a fixture that has `text`. */
const url = (file: string, text: string) => {
  const path = join(ROOT, file).split("\\").join("/");
  const line = readFileSync(path, "utf8")
    .split("\n")
    .findIndex((l) => l.includes(text));
  return `vscode://file/${encodeURI(path).replace(/^\//, "")}:${line + 1}:`;
};
const line = (s: InspectorState, text: string) => s.lines.find((l) => l.text.startsWith(text));
const detail = (s: InspectorState, text: string) => s.console.lines[String(line(s, text)?.seq)];

test("groups, tables, counts and failed assertions read as in a browser", async () => {
  await ui.wait((s) => s.rows.length > 0);
  await ui.action("panel", { panel: "Console" });
  await target.send("click", { selector: ".report" });
  const shown = await ui.wait((s) => line(s, "sent") !== undefined);
  expect(line(shown, "check: 1")).toBeUndefined();
  expect(detail(shown, "Checks")?.open).toBe(false);
  await ui.action("log", { op: "group", seq: line(shown, "Checks")!.seq });
  const open = await ui.wait((s) => line(s, "check: 1") !== undefined);
  const failed = open.lines.filter((l) => l.text.startsWith("Assertion failed"));
  expect(failed.map((l) => [l.kind, l.text])).toEqual([["error", "Assertion failed: 1 orders have no price"]]);

  const table = open.lines.find((l) => l.table)!;
  expect(table.table!.columns).toEqual(["item", "quantity", "price"]);
  const sorted = await ui.action("log", { op: "sort", seq: table.seq, column: 3 });
  expect(sorted.console.lines[String(table.seq)]!.rows).toEqual(["1", "0", "2"]);
}, 40000);

test("a table of rows that point at a large store stays small", async () => {
  await target.eval(`
    const store = { items: Array.from({ length: 20000 }, (_, i) => ({ i, text: "x".repeat(50) })) };
    console.table(Array.from({ length: 1000 }, (_, i) => ({ i, store })));
    0`);
  const shown = await ui.wait((s) => s.lines.some((l) => l.table?.columns.includes("store")));
  const line = shown.lines.find((l) => l.table?.columns.includes("store"))!;
  expect(line.table!.rows.length).toBe(1000);
  expect(line.table!.rows[999]!.cells[1]!.text).toBe("{items: Array(20000)}");
  expect(JSON.stringify(line).length).toBeLessThan(300_000);
  await ui.action("log", { op: "rows", seq: line.seq });
  await inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", "console-table.png"));
}, 20000);

test("the frames of a trace and of an error link to the lines they were written on", async () => {
  const mapped = (s: InspectorState, text: string, key: "stack" | "caller") =>
    detail(s, text)?.[key]?.filter((f) => f.url !== null) ?? [];
  const trace = await ui.wait((s) => mapped(s, "sent", "caller").length > 0);
  expect(mapped(trace, "sent", "caller")[0]!.url).toStartWith(url("orders.ts", 'console.trace("sent")'));

  await target.send("click", { selector: ".check" });
  const error = await ui.wait((s) => mapped(s, "Error: No price", "stack").length > 1);
  const frames = mapped(error, "Error: No price", "stack");
  expect(frames[0]!.url).toStartWith(url("orders.ts", "throw new Error"));
  expect(frames.some((f) => f.url!.startsWith(url("App.vue", "    sum();")))).toBe(true);
  expect(mapped(error, "Error: No price", "caller")[0]!.url).toStartWith(url("App.vue", "console.error(e)"));

  await inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", "console-stack.png"));
  const reply = await target.send("stack", { text: "x@sk://dev/1/no/such/module.ts:1:1\nmap@[native code]" });
  expect(reply.frames.map((f: { original?: unknown }) => f.original)).toEqual([undefined, undefined]);
}, 40000);

test("a reload empties the console unless the log is preserved", async () => {
  const restart = async () => {
    const { next } = await target.logs();
    await target.eval("location.reload(); 0").catch(() => {});
    const until = Date.now() + 15000;
    while (!(await target.logs(next)).entries.some((e) => e.kind === "reload") && Date.now() < until)
      await Bun.sleep(50);
    while ((await target.query(".report").catch(() => ({ count: 0 }))).count === 0 && Date.now() < until)
      await Bun.sleep(50);
  };
  await restart();
  const emptied = await ui.wait((s) => s.lines.some((l) => l.kind === "reload"));
  expect(line(emptied, "Error: No price")).toBeUndefined();

  await ui.palette("Preserve log");
  await target.send("click", { selector: ".check" });
  await ui.wait((s) => line(s, "Error: No price") !== undefined);
  await restart();
  const kept = await ui.wait((s) => s.lines.filter((l) => l.kind === "reload").length === 2);
  expect(line(kept, "Error: No price")).toBeDefined();

  // The inspector F12 opens ends with its app; the next one finds the log beside the build.
  const again = await launch({
    app: "devtools",
    inspector: target,
    label: "dt-console-again",
    env: { SK_DEVTOOLS_SETTINGS: join(inspector.slotDir, "devtools-settings.json") },
  });
  try {
    const s = await controls(again).wait((s) => s.console.preserve && s.lines.length > 0);
    expect(line(s, "Error: No price")).toBeDefined();
  } finally {
    await again.close();
  }
  await ui.palette("Preserve log");
}, 60000);
