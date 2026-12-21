// A rule after a state rule changes the element while the state holds, and its transition is painted
// as it is without the state.

import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
import { launch, readPng, SCREENSHOTS, type SkApp } from "../src/index";

setDefaultTimeout(30_000);

let app: SkApp;
if (SCREENSHOTS) {
  app = await launch({
    app: "packages/test/fixtures/state-transitions/src/main.ts",
    window: [560, 200],
    label: "state-transitions",
  });
  afterAll(() => app.close());
}

const run = (id: string, js: string) =>
  app.eval(`((el) => { ${js}; return 0; })(document.getElementById(${JSON.stringify(id)}))`);

const computed = (id: string): Promise<number> =>
  app.eval(`Number(getComputedStyle(document.getElementById(${JSON.stringify(id)})).opacity)`);

/** The opacity a black panel is drawn with over the white page. */
const painted = async (id: string): Promise<number> => {
  const box = await app.locator(`#${id}`).boundingBox();
  const shot = readPng(await app.screenshot());
  const k = shot.width / 560;
  return 1 - shot.at(Math.floor((box.x + 40) * k), Math.floor((box.y + 40) * k))[0] / 255;
};

/** Asserts that `id` is drawn between `low` and `high`, and that getComputedStyle agrees. */
const expectBetween = async (id: string, low: number, high: number) => {
  await Bun.sleep(100);
  const drawn = await painted(id);
  expect(drawn).toBeGreaterThan(low);
  expect(drawn).toBeLessThan(high);
  expect(Math.abs((await computed(id)) - drawn)).toBeLessThan(0.1);
};

const toggles = async (id: string) => {
  await run(id, 'el.classList.add("hidden")');
  await expectBetween(id, 0.2, 0.6);
  await run(id, 'el.classList.remove("hidden")');
  await expectBetween(id, 0.6, 0.95);
};

test.skipIf(!SCREENSHOTS)("an element in no state fades", async () => {
  await toggles("plain");
});

test.skipIf(!SCREENSHOTS)("a focused element fades", async () => {
  await run("focused", "el.focus()");
  await toggles("focused");
});

test.skipIf(!SCREENSHOTS)("an element around the focused one fades", async () => {
  await run("inner", "el.focus()");
  await toggles("within");
});

test.skipIf(!SCREENSHOTS)("a hovered element fades", async () => {
  await app.locator("#hovered").hover();
  await toggles("hovered");
});

test.skipIf(!SCREENSHOTS)("a pressed element fades", async () => {
  await app.send("mouse", { selector: "#pressed", kind: "down" });
  await toggles("pressed");
  await app.send("mouse", { selector: "#pressed", kind: "up" });
});

test.skipIf(!SCREENSHOTS)("the state's own value transitions, and a later rule goes on from it", async () => {
  await run("own", "el.focus()");
  await expectBetween("own", 0.55, 0.75);
  await run("own", 'el.classList.add("hidden")');
  await expectBetween("own", 0.2, 0.4);
  await run("own", 'el.classList.remove("hidden"); el.blur()');
  await expectBetween("own", 0.5, 0.75);
});

test.skipIf(!SCREENSHOTS)("a box follows the focus inside it, not its moves", async () => {
  await run("first", "el.focus()");
  await expectBetween("group", 0.55, 0.75);
  await run(
    "group",
    'globalThis.seen = []; for (const e of ["run", "cancel"]) el.addEventListener("transition" + e, (e) => seen.push(e.type))',
  );
  await app.locator("#second").click();
  await run("first", "el.focus()");
  await expectBetween("group", 0.55, 0.75);
  expect(await app.eval("seen")).toEqual([]);

  await run("first", 'el.addEventListener("blur", () => document.getElementById("third").focus(), { once: true })');
  await app.locator("#second").click();
  await expectBetween("group", 0.55, 0.75);
  expect(await app.eval("document.activeElement.id")).toBe("third");
  expect(await app.eval("seen")).toEqual([]);

  await run("first", "el.focus()");
  await run("first", "el.remove()");
  await expectBetween("group", 0.75, 0.95);
  expect(await app.eval("seen")).toEqual(["transitioncancel", "transitionrun"]);
});

const red = async (id: string): Promise<number> => {
  await Bun.sleep(100);
  const box = await app.locator(`#${id}`).boundingBox();
  const shot = readPng(await app.screenshot());
  const k = shot.width / 560;
  return shot.at(Math.floor((box.x + 25) * k), Math.floor((box.y + 25) * k))[0] / 255;
};

test.skipIf(!SCREENSHOTS)("an icon that inherits its colour takes the one a state gives it", async () => {
  const hover = (id: string) => app.locator(`#${id}`).hover();
  const enter: Record<string, () => Promise<unknown>> = {
    "icon-focus": () => run("icon-focus", "el.focus()"),
    "icon-within": () => run("icon-within", "el.focus()"),
    "icon-hover": () => hover("icon-hover"),
    "icon-group": () => hover("icon-group"),
    "icon-active": () => app.send("mouse", { selector: "#icon-active", kind: "down" }),
  };
  const drawn: Record<string, [number, number]> = {};
  for (const [id, into] of Object.entries(enter)) {
    const before = await red(id);
    await into();
    drawn[id] = [before, await red(id)].map(Math.round) as [number, number];
  }
  await app.send("mouse", { selector: "#icon-active", kind: "up" });
  expect(drawn).toEqual(Object.fromEntries(Object.keys(enter).map((id) => [id, [0, 1]])));

  await run("icon-half", "el.focus()");
  const half = await red("icon-half");
  expect(half).toBeGreaterThan(0.4);
  expect(half).toBeLessThan(0.65);

  await run("icon-within-holder", 'el.style.color = "#f00"');
  expect(await red("icon-within")).toBe(1);
});
