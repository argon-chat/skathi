// What <node-graph> tells assistive technology of its picture, as a UI Automation client reads it
// (crates/sk-app/examples/node_graph.rs).

import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { EXE_SUFFIX, launch, REPO, TARGET, uiaAct, uiaFormat, uiaSupported, uiaTree } from "../src/index";
import type { UiaNode } from "../src/index";

if (uiaSupported()) {
  const EXE = join(REPO, "target", TARGET, "debug", "examples", `node_graph${EXE_SUFFIX}`);
  const build = spawnSync("cargo", ["build", "-p", "sk-app", "--target", TARGET, "--example", "node_graph"], {
    cwd: REPO,
    encoding: "utf8",
    timeout: 900_000,
    windowsHide: true,
  });
  if (build.status !== 0) throw new Error(`building the node_graph example failed:\n${build.stderr}`);

  setDefaultTimeout(60_000);

  const app = await launch({
    app: "packages/test/fixtures/elements-anchors/src/main.ts",
    exe: EXE,
    window: [900, 560],
    label: "elements-access",
  });
  afterAll(() => app.close());

  const { x: left, y: top } = await app.locator(".graph").boundingBox();
  const dpr = Number(await app.eval("devicePixelRatio"));
  await app.eval(`globalThis.view = { scale: 1, x: 24, y: 24 }; globalThis.selected = [];
    const graph = document.querySelector(".graph");
    graph.addEventListener("view", e => view = e.detail);
    graph.addEventListener("select", e => selected = e.detail);`);
  const read = async <R>(what: string) => JSON.parse(String(await app.eval(`JSON.stringify(${what})`))) as R;
  const draws = async () => Number((await app.send("perf")).builds);

  /** The graph's own node, and those of its nodes. */
  async function walk() {
    const all = await uiaTree(app.pid, { minNodes: 26, timeout: 30_000 });
    const graph = all.find((n) => n.name === "Graph");
    if (!graph) throw new Error(`the graph is not in the tree\n${uiaFormat(all)}`);
    const items = all.filter((n) => n.type === "ListItem");
    const item = (name: RegExp) => {
      const found = items.filter((n) => name.test(n.name));
      expect(found).toHaveLength(1);
      return found[0]!;
    };
    return { all, graph, items, item };
  }

  /** Whether `node` is where the view shows node `index`, `by` having moved it. */
  async function standsAt(node: UiaNode, graph: UiaNode, column: number, by = 0) {
    const { scale, x, y } = await read<{ scale: number; x: number; y: number }>("view");
    expect(Math.abs(node.x - graph.x - (x + (column * 264 + by) * scale) * dpr)).toBeLessThan(2);
    expect(Math.abs(node.y - graph.y - y * dpr)).toBeLessThan(2);
    expect(Math.abs(node.w - 200 * scale * dpr)).toBeLessThan(2);
    expect(Math.abs(node.h - 116 * scale * dpr)).toBeLessThan(2);
  }

  test("a client reads every node, its state and where it is", async () => {
    const { all, graph, items, item } = await walk();
    expect(all.filter((n) => n.type === "List" && n.name === "Nodes")).toHaveLength(1);
    expect(items).toHaveLength(12);
    expect(items.every((n) => n.selected === false && n.value?.split(", ").length === 4)).toBe(true);
    await standsAt(item(/ 0$/), graph, 0);
    await standsAt(item(/ 1$/), graph, 1);
  });

  test("the rectangles follow a pan and a zoom that draw nothing", async () => {
    await Bun.sleep(300);
    const before = await draws();
    await app.send("wheel", { x: left + 90, y: top + 60, dx: -37, dy: -21 });
    await app.send("wheel", { x: left + 90, y: top + 60, dx: 0, dy: -200, ctrl: true });
    const { graph, item } = await walk();
    await standsAt(item(/ 0$/), graph, 0);
    await standsAt(item(/ 1$/), graph, 1);
    expect(await draws()).toBe(before);
  });

  test("a client selects a node, and moves with it", async () => {
    const { item } = await walk();
    await uiaAct(app.pid, "select", "ListItem", item(/ 1$/).name);
    expect(await read<number[]>("selected")).toEqual([1]);
    await app.eval("document.querySelector('.graph').focus()");
    await app.press("right");
    const after = await walk();
    expect(after.items.filter((n) => n.selected).map((n) => n.name)).toEqual([item(/ 1$/).name]);
    await standsAt(after.item(/ 1$/), after.graph, 1, 10);
    await standsAt(after.item(/ 0$/), after.graph, 0);
  });

  test("a client activates a node, and hears its new title", async () => {
    const { item } = await walk();
    await uiaAct(app.pid, "invoke", "Button", item(/ 0$/).name);
    await app.eval("document.querySelector('.rename').select()");
    await app.locator(".rename").type("Renamed");
    await app.press("enter");
    await Bun.sleep(200);
    const { items } = await walk();
    expect(items.map((n) => n.name)).toContain("Renamed");
    expect(items).toHaveLength(12);
    await app.expectNoErrors();
  });
}
