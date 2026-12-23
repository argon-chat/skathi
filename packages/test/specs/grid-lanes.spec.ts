import { afterAll, expect, test } from "bun:test";
import { launch, readPng, SCREENSHOTS } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/beforeinput/src/main.ts",
  window: [500, 400],
  label: "grid-lanes",
});
afterAll(() => app.close());

const columns = "grid-template-columns:100px 100px;gap:10px";
type Box = [number, number, number, number];

async function layout(css: string, items: (string | number)[]) {
  await app.eval(`(() => {
    document.getElementById("lanes")?.remove();
    const grid = document.createElement("div");
    grid.id = "lanes";
    grid.style.cssText = "position:fixed;left:20px;top:20px;width:210px;background:white;z-index:500;display:grid-lanes;fit-tolerance:0;" + ${JSON.stringify(css)};
    for (const style of ${JSON.stringify(items)}) {
      const item = document.createElement("div");
      item.style.cssText = typeof style === "number" ? "height:" + style + "px" : style;
      grid.appendChild(item);
    }
    document.body.appendChild(grid);
  })()`);
  return boxes();
}

async function boxes(): Promise<Box[]> {
  const grid = (await app.query("#lanes")).nodes[0]!.bounds!;
  const { nodes } = await app.query("#lanes > div");
  return nodes.map(({ bounds }) => {
    const { x, y, w, h } = bounds!;
    return [x - grid.x, y - grid.y, w, h];
  });
}

async function computed(...names: string[]) {
  return JSON.parse(
    String(
      await app.eval(`JSON.stringify(${JSON.stringify(names)}.map(n =>
    getComputedStyle(document.getElementById("lanes")).getPropertyValue(n)))`),
    ),
  ) as string[];
}

test("ordinary grid ignores an intrinsic auto-repeat and keeps its earlier template", async () => {
  const css = "display:grid;grid-template-columns:repeat(3,60px);grid-template-columns:repeat(auto-fill,auto)";
  expect(await layout(css, [10, 10, 10])).toEqual([
    [0, 0, 60, 10],
    [60, 0, 60, 10],
    [120, 0, 60, 10],
  ]);
  await app.eval('document.getElementById("lanes").style.width = "240px"');
  expect((await boxes()).map(([x]) => x)).toEqual([0, 60, 120]);
  await app.eval('document.getElementById("lanes").style.removeProperty("grid-template-columns")');
  expect((await boxes()).map(([x]) => x)).toEqual([0, 0, 0]);
});

test("percentage comparisons use each lane's span and absolute area", async () => {
  expect(
    await layout("display:block grid-lanes;" + columns + ";height:120px", [
      "height:20px;width:min(100%,150px)",
      "height:20px;position:absolute;grid-column:2/3;top:10px;left:0;width:min(100%,150px)",
      "height:20px;grid-column:span 2;width:min(100%,150px)",
    ]),
  ).toEqual([
    [0, 0, 100, 20],
    [110, 10, 100, 20],
    [0, 30, 150, 20],
  ]);
  expect(
    await layout("display:inline grid-lanes;grid-template-rows:30px 40px;gap:10px;height:80px", [
      "width:20px;height:min(100%,50px)",
    ]),
  ).toEqual([[0, 0, 20, 30]]);
});

test("shortest column, gaps, spanning and explicit placement react to a height change", async () => {
  expect(await layout(columns, [60, 20, 10, "grid-column:span 2;height:20px", "grid-column:2;height:10px"])).toEqual([
    [0, 0, 100, 60],
    [110, 0, 100, 20],
    [110, 30, 100, 10],
    [0, 70, 210, 20],
    [110, 100, 100, 10],
  ]);
  expect(
    await computed("display", "grid-lanes-direction", "grid-template-columns", "grid-template-rows", "fit-tolerance"),
  ).toEqual(["grid-lanes", "normal", "100px 100px", "none", "0px"]);
  await app.eval('document.querySelector("#lanes > div").style.height="10px"');
  expect((await boxes()).slice(2, 4)).toEqual([
    [0, 20, 100, 10],
    [0, 40, 210, 20],
  ]);
});

test("rows control the axis unless a direction overrides the templates", async () => {
  const row = "display:inline-grid-lanes;grid-template-rows:30px 40px;gap:10px;height:80px";
  const items = ["width:60px", "width:20px", "width:10px"];
  const expected: Box[] = [
    [0, 0, 60, 30],
    [0, 40, 20, 40],
    [30, 40, 10, 40],
  ];
  expect(await layout(row, items)).toEqual(expected);
  // `position: fixed` makes the box block-level.
  expect(await computed("display", "grid-template-rows")).toEqual(["grid-lanes", "30px 40px"]);
  expect(await layout(row + ";grid-template-columns:210px;grid-lanes-direction:row", items)).toEqual(expected);
  expect(await computed("grid-lanes-direction")).toEqual(["row"]);
  expect(await layout(row + ";grid-template-columns:100px 100px;grid-lanes-direction:column", [10, 20])).toEqual([
    [0, 0, 100, 10],
    [110, 0, 100, 20],
  ]);
});

test("an inline-level display computes to its block-level one in a flex or grid container and out of flow", async () => {
  const displays = {
    inline: "block",
    "inline-block": "block",
    "inline-flex": "flex",
    "inline-grid": "grid",
    "inline-grid-lanes": "grid-lanes",
  };
  const seen = await app.eval(`(() => {
    const read = (parent, position) => {
      const box = document.createElement("div");
      box.style.cssText = "position:fixed;left:0;top:0;width:200px;display:" + parent;
      document.body.appendChild(box);
      const found = ${JSON.stringify(Object.keys(displays))}.map((display) => {
        const child = document.createElement("div");
        child.style.cssText = "position:" + position + ";display:" + display;
        box.appendChild(child);
        return getComputedStyle(child).display;
      });
      box.remove();
      return found;
    };
    return [["block", "static"], ["flex", "static"], ["grid", "static"], ["grid-lanes", "static"],
      ["block", "absolute"], ["block", "fixed"]].map(([parent, position]) => read(parent, position));
  })()`);
  const blocks = Object.values(displays);
  expect(seen).toEqual([Object.keys(displays), blocks, blocks, blocks, blocks, blocks]);
});

test("fit tolerance uses the grid axis and the local font size", async () => {
  for (const [tolerance, x] of [
    ["0px", 110],
    ["normal", 0],
    ["infinite", 0],
    ["5%", 0],
    ["calc(5% - 2px)", 110],
  ] as const) {
    const positions = await layout(columns + ";font-size:11px;fit-tolerance:" + tolerance, [30, 20, 10]);
    expect(positions[2]![0]).toBe(x);
    expect(await computed("fit-tolerance")).toEqual([tolerance]);
  }
  expect(
    await app.eval(
      'CSS.supports("display","grid-lanes") && !CSS.supports("display","masonry") && !CSS.supports("fit-tolerance","-2px") && !CSS.supports("grid-lanes-direction","across")',
    ),
  ).toBe(true);
});

test("custom properties select the display and tolerance at computed value time", async () => {
  const values = "--layout:grid-lanes;--t:12px;display:var(--layout);fit-tolerance:var(--t)";
  expect((await layout(columns + ";" + values, [30, 20, 10]))[2]).toEqual([0, 40, 100, 10]);
  expect(await computed("display", "fit-tolerance")).toEqual(["grid-lanes", "12px"]);
  await app.eval('document.getElementById("lanes").style.setProperty("--t", "0px")');
  expect((await boxes())[2]).toEqual([110, 30, 100, 10]);
});

test("negative calc results clamp to a zero used tolerance", async () => {
  for (const tolerance of ["calc(1% - 10px)", "calc(-3px)"]) {
    const pos = await layout(columns + ";fit-tolerance:" + tolerance, [60, 20, 10]);
    expect(pos[2]).toEqual([110, 30, 100, 10]);
  }
});

test("first baselines in one row and grid-axis self alignment", async () => {
  const row = "grid-template-rows:50px;column-gap:5px;align-items:first baseline";
  const items = ["width:20px;height:20px", "width:20px;height:30px"];
  expect(await layout(row, items)).toEqual([
    [0, 10, 20, 20],
    [25, 0, 20, 30],
  ]);
  expect(await layout(columns + ";justify-items:end", ["width:25px;height:10px"])).toEqual([[75, 0, 25, 10]]);
});

test("dense backfills the space left by a spanning card", async () => {
  const items = [60, 20, "height:20px;grid-column:span 2", 20];
  expect((await layout(columns, items))[3]).toEqual([0, 100, 100, 20]);
  expect((await layout(columns + ";grid-auto-flow:dense", items))[3]).toEqual([110, 30, 100, 20]);
});

test("intrinsic auto-fill tracks follow available width and auto-fit collapses unused tracks", async () => {
  const tracks = "grid-template-columns:repeat(auto-fill,max-content);gap:10px";
  const card = "width:60px;height:20px";
  expect(await layout(tracks, [card, card, card])).toEqual([
    [0, 0, 60, 20],
    [70, 0, 60, 20],
    [140, 0, 60, 20],
  ]);
  await app.eval('document.getElementById("lanes").style.width="130px"');
  expect((await boxes())[2]).toEqual([0, 30, 60, 20]);
  await layout(tracks.replace("auto-fill", "auto-fit"), [card, card]);
  expect(await computed("grid-template-columns")).toEqual(["60px 60px 0px"]);
});

test("track changes and animated container widths follow regular grid layout", async () => {
  for (const display of ["grid", "grid-lanes"]) {
    await layout(`display:${display};${columns};transition:grid-template-columns 60s linear`, [20, 20]);
    await app.eval('document.getElementById("lanes").style.gridTemplateColumns="60px 1fr"');
    expect(await boxes()).toEqual([
      [0, 0, 60, 20],
      [70, 0, 140, 20],
    ]);
    await app.eval(`(() => {
      const grid = document.getElementById("lanes");
      const animation = grid.animate([{ width: "210px" }, { width: "310px" }], 2000);
      animation.pause();
      animation.currentTime = 1000;
    })()`);
    expect((await boxes())[1]).toEqual([70, 0, 190, 20]);
  }
});

test("stack alignment and an absolutely positioned item leave placement independent", async () => {
  expect(
    await layout(columns + ";align-content:center;height:140px", [
      40,
      "position:absolute;grid-column:2;top:5px;width:30px;height:90px",
      20,
    ]),
  ).toEqual([
    [0, 50, 100, 40],
    [110, 5, 30, 90],
    [110, 50, 100, 20],
  ]);
});

test.skipIf(!SCREENSHOTS)("the inspector outlines actual lane edges on an empty second track", async () => {
  await layout(columns + ";height:120px", [20]);
  const node = (await app.query("#lanes")).nodes[0]!;
  try {
    await app.send("highlight", { node: node.id });
    const scale = Number(await app.eval("devicePixelRatio"));
    const shot = readPng(await app.screenshot());
    const color = (x: number) =>
      shot.at(Math.round((node.bounds!.x + x) * scale), Math.round((node.bounds!.y + 60) * scale));
    const [r, g, b] = color(110);
    expect(b - g).toBeGreaterThan(80);
    expect(r).toBeGreaterThan(g);
    expect(color(105)).toEqual(color(150));
  } finally {
    await app.send("highlight", { clear: true });
  }
});
