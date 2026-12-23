import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
import { launch, type SkApp } from "../src/index";

setDefaultTimeout(30_000);

const app = await launch({
  app: "packages/test/fixtures/layout-transition/src/main.ts",
  window: [700, 520],
  label: "layout-transition",
});
afterAll(() => app.close());
await steady(app);

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}
type Sample = { t: number } & Record<string, Box>;

/** On a CI machine a motion started while a new window warms up can lose most of its frames. */
async function steady(host: SkApp) {
  await host.eval(`(() => {
    globalThis.steady = 0;
    let last = performance.now();
    const step = () => {
      const now = performance.now();
      steady = now - last < 50 ? steady + 1 : 0;
      last = now;
      if (steady < 20) requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
    return 0;
  })()`);
  const deadline = Date.now() + 10_000;
  while ((await host.eval("steady")) < 20 && Date.now() < deadline) await Bun.sleep(30);
}

/** Runs `change`, then reads the drawn boxes of `ids` in every frame for `ms`. */
async function film(host: SkApp, change: string, ids: string[], ms: number): Promise<Sample[]> {
  await host.eval(`(() => {
    const box = (id) => {
      const r = document.getElementById(id).getBoundingClientRect();
      return { x: r.x, y: r.y, w: r.width, h: r.height };
    };
    const film = (globalThis.film = { samples: [], done: false });
    const shoot = (t) => film.samples.push({ t, ...Object.fromEntries(${JSON.stringify(ids)}.map((id) => [id, box(id)])) });
    shoot(-1);
    const start = performance.now();
    ${change};
    const step = () => {
      const t = performance.now() - start;
      shoot(t);
      if (t < ${ms}) requestAnimationFrame(step);
      else film.done = true;
    };
    requestAnimationFrame(step);
    return 0;
  })()`);
  const deadline = Date.now() + ms + 5000;
  while (!(await host.eval("film.done")) && Date.now() < deadline) await Bun.sleep(30);
  return host.eval("film.samples");
}

const track = (samples: Sample[], id: string, side: keyof Box) => samples.map((s) => s[id]![side]);

type Div = [id: string, css: string, children?: Div[]];

/** Covers the page with these boxes, in place of the ones of the last call. */
async function stage(host: SkApp, children: Div[]) {
  const root: Div = ["stage", "position:absolute;left:0;top:0;width:700px;height:520px;background:#111", children];
  await host.eval(`(() => {
    const build = ([id, css, children = []]) => {
      const div = document.createElement("div");
      div.id = id;
      div.style.cssText = css;
      div.append(...children.map(build));
      return div;
    };
    document.getElementById("stage")?.remove();
    document.querySelector(".page").appendChild(build(${JSON.stringify(root)}));
    return 0;
  })()`);
  await Bun.sleep(200);
}

/** Equal but for the rounding of edges to pixels. */
function near(actual: number, expected: number) {
  expect(Math.abs(actual - expected)).toBeLessThanOrEqual(1.1);
}

/** Drawn on its way from `from` to `to`, without a step past either end or back. */
function travels(values: number[], from: number, to: number, times: number[] = []) {
  const sign = Math.sign(to - from);
  expect(values[0]).toBeCloseTo(from, 0);
  expect(values.at(-1)).toBeCloseTo(to, 0);
  const between = values.filter((v) => Math.abs(v - from) > 2 && Math.abs(v - to) > 2);
  expect(between.length, `frames at ${times.map(Math.round).join(" ")} ms`).toBeGreaterThan(4);
  for (let i = 1; i < values.length; i++) expect((values[i]! - values[i - 1]!) * sign).toBeGreaterThan(-1.1);
}

async function reorders(host: SkApp, change: string) {
  const samples = await film(host, change, ["row-a", "row-b", "row-c", "row-d", "row-e"], 800);
  const times = samples.map((s) => s.t);
  const top = samples[0]!["row-a"]!.y;
  travels(track(samples, "row-a", "y"), top, top + 120, times);
  travels(track(samples, "row-e", "y"), top + 120, top, times);
  travels(track(samples, "row-b", "y"), top + 30, top + 90, times);
  for (const y of track(samples, "row-c", "y")) expect(y).toBeCloseTo(top + 60, 0);
}

test("a keyed v-for reorder moves every row to its new place, without a layout per frame", async () => {
  await app.send("trace", { op: "start" });
  await reorders(app, "rows.value = [...rows.value].reverse()");
  const { frames }: { frames: { restyle?: { nodes: number }; draw?: { n: number; taffy: number } }[] } = await app.send(
    "trace",
    { op: "stop", frames: true },
  );
  const drawn = frames.filter((f) => f.draw?.n);
  expect(drawn.length).toBeGreaterThan(4);
  expect(drawn.filter((f) => f.restyle?.nodes).length).toBeLessThan(4);
});

test("a keyed each reorder moves every row in Svelte", async () => {
  const svelte = await launch({
    app: "packages/test/fixtures/layout-transition/src/svelte.ts",
    window: [700, 520],
    label: "layout-transition-svelte",
  });
  try {
    await steady(svelte);
    await reorders(svelte, `setRows(["e", "d", "c", "b", "a"])`);
    await svelte.expectNoErrors();
  } finally {
    await svelte.close();
  }
});

test("hit testing follows what is drawn and offsets report the layout", async () => {
  const card = `document.getElementById("card")`;
  await film(app, `${card}.style.left = "80px"`, ["card"], 100);
  const seen = await app.eval(`(() => {
    const now = ${card}.getBoundingClientRect();
    const hit = (x) => ${card}.contains(document.elementFromPoint(x, now.y + 20));
    return { x: now.x, left: ${card}.offsetLeft, drawn: hit(now.x + 50), target: hit(85) };
  })()`);
  expect(seen.left).toBe(80);
  expect(seen.x).toBeGreaterThan(200);
  expect(seen.x).toBeLessThan(380);
  expect(seen).toMatchObject({ drawn: true, target: false });
  await film(app, `${card}.style.left = ""`, ["card"], 750);
});

test("a spring sent back in flight carries on before it turns", async () => {
  await film(app, `document.getElementById("ball").className = "ball on"`, ["ball"], 130);
  const back = await film(app, `document.getElementById("ball").className = "ball"`, ["ball"], 1500);
  const xs = track(back, "ball", "x");
  expect(xs[0]).toBeGreaterThan(30);
  expect(Math.max(...xs)).toBeGreaterThan(xs[0]! + 10);
  expect(xs.at(-1)).toBeCloseTo(10, 0);
});

test("a nested element rides along with its parent and moves inside it by its own", async () => {
  const toggle = (name: string) => `document.getElementById("nest").classList.toggle("${name}")`;
  const down = await film(app, toggle("down"), ["outer", "inner"], 750);
  travels(track(down, "outer", "y"), 10, 130);
  for (const s of down) expect(s["inner"]!.y - s["outer"]!.y).toBeCloseTo(10, 0);
  const both = await film(app, `${toggle("down")}; ${toggle("aside")}`, ["outer", "inner"], 750);
  travels(track(both, "outer", "y"), 130, 10);
  travels(track(both, "inner", "x"), 210, 310);
  for (const s of both) expect(s["inner"]!.y - s["outer"]!.y).toBeCloseTo(10, 0);
});

test("scrolling is not a move, and a move during a scroll is only the layout's part", async () => {
  const port = `document.getElementById("port")`;
  const scrolled = await film(app, `${port}.scrollTop = 50`, ["cell-p", "cell-q"], 300);
  for (const s of scrolled.slice(2)) expect(s["cell-p"]!.y).toBeCloseTo(scrolled[0]!["cell-p"]!.y - 50, 0);
  const both = await film(
    app,
    `${port}.scrollTop = 80; cells.value = ["q", "p", "r", "s", "t"]`,
    ["cell-p", "cell-r"],
    750,
  );
  travels(track(both.slice(2), "cell-p", "y"), both[2]!["cell-p"]!.y, 220 - 80 + 40);
  expect(both[2]!["cell-p"]!.y).toBeLessThan(220 - 80 + 15);
  for (const s of both.slice(2)) expect(s["cell-r"]!.y).toBeCloseTo(220, 0);
});

test("an element put under another parent moves from where it was seen", async () => {
  const from: Box = (await film(app, "0", ["cell-t"], 30))[0]!["cell-t"]!;
  const samples = await film(
    app,
    `document.getElementById("port-far").appendChild(document.getElementById("cell-t"))`,
    ["cell-t"],
    750,
  );
  travels(track(samples, "cell-t", "x"), from.x, 200);
  travels(track(samples, "cell-t", "y"), from.y, 220);
});

test("a new size grows the box and leaves its content alone", async () => {
  const samples = await film(app, `document.getElementById("card").classList.add("wide")`, ["card", "label"], 750);
  travels(track(samples, "card", "w"), 100, 260);
  for (const s of samples) expect(s["label"]!.w).toBeCloseTo(60, 0);
  expect(await app.eval(`document.getElementById("card").offsetWidth`)).toBe(260);
});

test("an element that was not rendered, a window resize and a sibling's own animation do not start a move", async () => {
  const hidden = await film(
    app,
    `const card = document.getElementById("card"); card.style.display = "none";
     requestAnimationFrame(() => requestAnimationFrame(() => { card.style.left = "40px"; card.style.display = ""; }))`,
    ["card"],
    400,
  );
  expect(new Set(track(hidden.slice(1), "card", "x").filter((x) => x > 0))).toEqual(new Set([40]));

  const pushed = await film(
    app,
    `document.getElementById("pusher").className = "pusher open"`,
    ["above", "pushed"],
    700,
  );
  expect(pushed.at(-1)!["pushed"]!.y).toBeCloseTo(380, 0);
  // Its place follows the growing box; a move of its own would trail behind.
  for (const s of pushed) near(s["pushed"]!.y, s["above"]!.y + s["above"]!.h);

  const resized = await film(app, "resizeTo(outerWidth - 60, outerHeight)", ["edge"], 900);
  const xs = [...new Set(track(resized, "edge", "x").map(Math.round))];
  expect(xs.length).toBe(2);
});

test("rows outside the view are followed too, and a box placed right after its insertion is there at once", async () => {
  await app.eval(`(() => {
    const port = document.createElement("div");
    port.id = "long";
    port.style.cssText = "position:absolute;left:400px;top:360px;width:120px;height:100px;overflow:auto;display:flex;flex-direction:column";
    for (let i = 0; i < 200; i++) {
      const row = document.createElement("div");
      row.id = "long-" + i;
      row.className = "row";
      row.style.flex = "none";
      port.appendChild(row);
    }
    document.querySelector(".page").appendChild(port);
    return 0;
  })()`);
  await Bun.sleep(200);
  const seen = await film(app, `document.getElementById("long").scrollTop = 3000`, ["long-100"], 200);
  expect(new Set(track(seen.slice(1), "long-100", "y")).size).toBe(1);
  const first = await film(
    app,
    `document.getElementById("long").insertBefore(document.getElementById("long-150"), document.getElementById("long-100"))`,
    ["long-150"],
    750,
  );
  travels(track(first, "long-150", "y"), first[0]!["long-150"]!.y, first[0]!["long-150"]!.y - 1500);

  const placed = await film(
    app,
    `const pop = document.createElement("div");
     pop.id = "pop"; pop.className = "ball"; document.querySelector(".page").appendChild(pop);
     pop.getBoundingClientRect(); pop.style.left = "300px"`,
    ["card"],
    50,
  );
  expect(placed.length).toBeGreaterThan(1);
  const pop = await film(app, "0", ["pop"], 200);
  expect(new Set(track(pop, "pop", "x"))).toEqual(new Set([300]));
});

const MOVES = "layout-transition:600ms linear;";

test("a panel that opens inside an element takes it and what it pushes along, and nothing else", async () => {
  await stage(app, [
    [
      "column",
      "position:absolute;left:10px;top:10px;width:200px",
      [
        [
          "tabs",
          "display:flex",
          [
            ["tab-a", `width:40px;height:20px;${MOVES}`],
            ["tab-b", `width:40px;height:20px;${MOVES}`],
          ],
        ],
        [
          "opens",
          MOVES,
          [
            ["title", "height:20px"],
            ["body", "", [["panel", "height:0;overflow:hidden;transition:height 300ms linear"]]],
          ],
        ],
        ["next", `height:20px;${MOVES}`],
      ],
    ],
  ]);
  const samples = await film(
    app,
    `document.getElementById("panel").style.height = "200px";
     document.getElementById("tabs").style.flexDirection = "row-reverse";
     document.getElementById("tabs").style.justifyContent = "flex-end"`,
    ["panel", "opens", "next", "tab-a"],
    800,
  );
  for (const s of samples) {
    near(s["opens"]!.h, 20 + s["panel"]!.h);
    near(s["next"]!.y, s["opens"]!.y + s["opens"]!.h);
  }
  travels(track(samples, "next", "y"), 50, 250);
  travels(track(samples, "tab-a", "x"), 10, 50);
});

test("an element inside a neighbour of a running motion keeps the place it has in the window", async () => {
  await stage(app, [
    [
      "split",
      "position:absolute;left:0;top:0;width:700px;height:100px;display:flex",
      [
        ["side", "width:0;flex:none;transition:width 300ms linear"],
        [
          "main",
          `flex:1;display:flex;justify-content:flex-end;${MOVES}`,
          [["pinned", `width:50px;height:50px;${MOVES}`]],
        ],
      ],
    ],
  ]);
  const samples = await film(
    app,
    `document.getElementById("side").style.width = "300px"`,
    ["side", "main", "pinned"],
    800,
  );
  travels(track(samples, "main", "x"), 0, 300);
  for (const s of samples) {
    near(s["main"]!.x, s["side"]!.w);
    near(s["pinned"]!.x, 650);
  }
});

test("rows put in above the view with the scroll position corrected stay where they are", async () => {
  const row = `flex:none;height:30px;${MOVES}`;
  await stage(app, [
    [
      "chat",
      "position:absolute;left:10px;top:10px;width:200px;height:200px;overflow:auto;display:flex;flex-direction:column",
      Array.from({ length: 20 }, (_, i): Div => [`chat-${i}`, row]),
    ],
  ]);
  await film(app, `document.getElementById("chat").scrollTop = 150`, ["chat"], 60);
  const samples = await film(
    app,
    `const chat = document.getElementById("chat");
     const before = chat.scrollHeight;
     for (let i = 0; i < 10; i++) {
       const div = document.createElement("div");
       div.style.cssText = ${JSON.stringify(row)};
       chat.insertBefore(div, chat.firstChild);
     }
     chat.scrollTop += chat.scrollHeight - before`,
    ["chat-6", "chat-10"],
    300,
  );
  for (const s of samples) {
    near(s["chat-6"]!.y, 40);
    near(s["chat-10"]!.y, 160);
  }
  await app.eval(`(document.getElementById("stage").remove(), 0)`);
});

test("the declaration reads back and prefers-reduced-motion turns it off in CSS", async () => {
  expect(await app.eval(`getComputedStyle(document.getElementById("ball")).layoutTransition`)).toBe("0.6s spring()");
  expect(
    await app.eval(`[CSS.supports("layout-transition", "300ms ease-out"), CSS.supports("layout-transition", "ease")]`),
  ).toEqual([true, false]);
  await app.send("emulate", { feature: "prefers-reduced-motion", value: "reduce" });
  const samples = await film(app, "rows.value = [...rows.value].reverse()", ["row-a"], 200);
  const ys = track(samples.slice(1), "row-a", "y");
  expect(new Set(ys).size).toBe(1);
  expect(ys[0]).not.toBe(samples[0]!["row-a"]!.y);
  await app.expectNoErrors();
});
