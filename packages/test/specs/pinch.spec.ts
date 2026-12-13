import { afterAll, expect, test } from "bun:test";
import { launch, WAYLAND } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/pinch/src/main.ts",
  window: [400, 320],
  label: "trackpad-pinch",
});
afterAll(() => app.close());

test("trackpad zoom bubbles at the gesture centre, preserves modifiers and leaves scrolling to the app", async () => {
  await app.locator("#probe").waitFor();
  await app.eval(`globalThis.samples = [];
    const box = document.getElementById("scrollbox");
    for (const type of ["gesturestart", "gesturechange", "wheel", "gestureend"]) {
      box.addEventListener(type, e => samples.push([e.type, e.target.id, e instanceof GestureEvent, e.scale,
        e.rotation, e.ctrlKey, e.altKey, e.shiftKey, e.metaKey, e.clientX, e.clientY, e.deltaMode, e.deltaY, e.cancelable]));
    }`);
  const sent = await app.send("pinch", { selector: "#probe", scale: 1.5, alt: true, shift: true, meta: true });
  expect(sent.defaultPrevented).toBe(false);
  const values = JSON.parse(String(await app.eval("JSON.stringify(samples)"))) as (
    string | number | boolean | null
  )[][];
  expect(values.map((v) => v[0])).toEqual(["gesturestart", "gesturechange", "wheel", "gestureend"]);
  for (const entry of values) {
    expect(entry[1]).toBe("probe");
    expect(entry.slice(6, 11)).toEqual([true, true, true, sent.x, sent.y]);
    expect(entry[13]).toBe(true);
  }
  expect(values.filter((v) => v[2]).map((v) => [v[3], v[4], v[5]])).toEqual([
    [1, 0, false],
    [1.5, 0, false],
    [1.5, 0, false],
  ]);
  expect(values[2]![5]).toBe(true);
  expect(values[2]![11]).toBe(0);
  expect(Number(values[2]![12])).toBeCloseTo(-100 * Math.log(1.5), 5);
  expect(await app.eval("document.getElementById('scrollbox').scrollTop")).toBe(0);

  await app.eval(`samples.length = 0;
    document.getElementById("probe").addEventListener("gesturechange", e => e.preventDefault(), {once:true});`);
  expect((await app.send("pinch", { selector: "#probe", scale: 2 })).defaultPrevented).toBe(true);
  expect(JSON.parse(String(await app.eval("JSON.stringify(samples.map(row => row[0]))")))).toEqual([
    "gesturestart",
    "gesturechange",
    "gestureend",
  ]);
  await app.eval(`samples.length = 0;
    document.getElementById("probe").addEventListener("wheel", e => e.preventDefault(), {once:true});`);
  expect((await app.send("pinch", { selector: "#probe", scale: 0.5 })).defaultPrevented).toBe(true);
  expect(await app.eval("samples[2][12] > 0")).toBe(true);
  expect(await app.eval("document.getElementById('scrollbox').scrollTop")).toBe(0);
});

test("successive updates multiply and a cancellation resets the gesture", async () => {
  await app.locator("#probe").waitFor();
  await app.eval(`globalThis.scaleEvents = [];
    for (const name of ["gesturestart", "gesturechange", "gestureend"]) {
      document.getElementById("probe").addEventListener(name, e => scaleEvents.push([name, e.scale, e.ctrlKey]));
    }`);
  const at = { selector: "#probe", ctrl: true };
  await app.send("pinch", { ...at, kind: "start" });
  await app.send("pinch", { ...at, kind: "change", scale: 1.5 });
  await app.send("pinch", { ...at, kind: "change", scale: 0.5 });
  await app.send("pinch", { ...at, kind: "cancel" });
  await app.send("pinch", { selector: "#probe", scale: 2 });
  expect(JSON.parse(String(await app.eval("JSON.stringify(scaleEvents)")))).toEqual([
    ["gesturestart", 1, true],
    ["gesturechange", 1.5, true],
    ["gesturechange", 0.75, true],
    ["gestureend", 0.75, true],
    ["gesturestart", 1, false],
    ["gesturechange", 2, false],
    ["gestureend", 2, false],
  ]);
});

test("a final magnification reaches gestureend before its cancellable wheel", async () => {
  const at = { selector: "#probe" };
  await app.locator(at.selector).waitFor();
  await app.eval(`globalThis.finalPinchEvents = [];
    const target = document.getElementById("probe");
    for (const name of ["gesturechange", "gestureend", "wheel"]) {
      target.addEventListener(name, e => finalPinchEvents.push([name, e.scale ?? e.deltaY]));
    }`);
  for (const cancel of [false, true]) {
    await app.eval("finalPinchEvents.length = 0");
    await app.send("pinch", { ...at, kind: "start" });
    if (cancel) {
      await app.eval(
        'document.getElementById("probe").addEventListener("gestureend", e => e.preventDefault(), {once:true})',
      );
    }
    expect((await app.send("pinch", { ...at, kind: "end", scale: 1.25 })).defaultPrevented).toBe(cancel);
    const events = JSON.parse(String(await app.eval("JSON.stringify(finalPinchEvents)"))) as [string, number][];
    expect(events.map(([name]) => name)).toEqual(cancel ? ["gestureend"] : ["gestureend", "wheel"]);
    expect(events[0]![1]).toBe(1.25);
    if (!cancel) expect(events[1]![1]).toBeCloseTo(-100 * Math.log(1.25), 5);
  }
});

test("d3-zoom handles pinch and ordinary Ctrl+wheel", async () => {
  await app.locator("#map").waitFor();
  expect((await app.send("pinch", { selector: "#map", scale: 1.2 })).defaultPrevented).toBe(true);
  const zoomed = Number(await app.eval("document.getElementById('map').dataset.scale"));
  expect(zoomed).toBeGreaterThan(1);
  await app.send("wheel", { selector: "#map", dy: 80, ctrl: true });
  const afterWheel = Number(await app.eval("document.getElementById('map').dataset.scale"));
  expect(afterWheel).toBeGreaterThan(0);
  expect(afterWheel).toBeLessThan(zoomed);
  expect(await app.eval("document.getElementById('scrollbox').scrollTop")).toBe(0);
});

test("a moving pinch tracks its centre and keeps each window's gesture independent", async () => {
  await app.locator("#child").waitFor();
  await app.eval(`globalThis.routes = [];
    for (const id of ["probe", "map", "child"]) {
      const node = document.getElementById(id);
      for (const type of ["gesturestart", "gesturechange", "gestureend", "wheel"]) {
        node.addEventListener(type, e => routes.push([type, e.target.id, e.scale ?? null, e.clientX, e.clientY]), true);
      }
    }`);
  await app.send("pinch", { kind: "start", selector: "#probe" });
  await app.send("pinch", { kind: "start", selector: "#child" });
  const moved = await app.send("pinch", { kind: "change", selector: "#map", scale: 2 });
  await app.send("pinch", { kind: "change", selector: "#child", scale: 0.5 });
  await app.send("pinch", { kind: "end", selector: "#child" });
  await app.send("pinch", { kind: "end", x: moved.x, y: moved.y });
  const routes = JSON.parse(String(await app.eval("JSON.stringify(routes)"))) as unknown[][];
  expect(routes.map((row) => row.slice(0, 3))).toEqual([
    ["gesturestart", "probe", 1],
    ["gesturestart", "child", 1],
    ["gesturechange", "probe", 2],
    ["wheel", "map", null],
    ["gesturechange", "child", 0.5],
    ["wheel", "child", null],
    ["gestureend", "child", 0.5],
    ["gestureend", "probe", 2],
  ]);
  for (const index of [2, 3, 7]) expect(routes[index]!.slice(3)).toEqual([moved.x, moved.y]);
});

test("pinchResize takes a whole gesture unless gesturestart is cancelled", async () => {
  const at = { selector: "#probe" };
  await app.locator(at.selector).waitFor();
  await app.locator("#child").waitFor();
  const run = (body: string) => app.eval(`(() => { const w = __SK_WINDOW__.appWindow; ${body} })()`);
  const until = async (condition: string) => {
    const deadline = Date.now() + 8000;
    while (!(await run(`__SK_WINDOW__.refresh(); return !!(${condition})`))) {
      if (Date.now() > deadline) throw new Error(`Timed out waiting for ${condition}`);
      await Bun.sleep(25);
    }
  };
  expect(await run("return w.pinchResize === null")).toBe(true);
  try {
    expect(await run("w.pinchResize = {keepAspect:false}; return w.pinchResize.keepAspect")).toBe(false);
    for (const invalid of ["true", "[]", "{keepAspect: 1}"]) {
      expect(await run(`try { w.pinchResize = ${invalid} } catch(e) { return e.name }`)).toBe("TypeError");
    }
    await run(`
      w.pinchResize = {};
      globalThis.startClient = w.chrome.client;
      globalThis.startOuter = w.getBounds();
      globalThis.pinchSizes = [];
      globalThis.pinchWheels = 0;
      for (const type of ["resizestart", "resize", "resizeend"])
        w.addEventListener(type, () => pinchSizes.push(type));
      const target = document.getElementById("probe");
      target.addEventListener("gesturestart", e => { if (e.altKey) e.preventDefault() });
      target.addEventListener("wheel", e => { if (e.ctrlKey) pinchWheels++ });`);
    expect(await run("return w.pinchResize.keepAspect")).toBe(true);
    await app.send("pinch", { ...at, scale: 1.2, alt: true });
    await app.send("wheel", { ...at, dy: 20, ctrl: true });
    await app.send("pinch", { selector: "#child", scale: 1.5 });
    expect(await run("return pinchWheels")).toBe(2);
    expect(await run("return pinchSizes.length")).toBe(0);

    await app.send("pinch", { ...at, kind: "start" });
    await app.send("pinch", { ...at, kind: "change", scale: 0.75 });
    await until(`pinchSizes.includes("resize") && Math.abs(w.chrome.client.width - startClient.width * .75) <= 1
      && Math.abs(w.chrome.client.height - startClient.height * .75) <= 1`);
    if (!WAYLAND) {
      expect(
        await run(`const next = w.getBounds();
        return Math.abs(next.x + next.width/2 - startOuter.x - startOuter.width/2) <= 1 &&
          Math.abs(next.y + next.height/2 - startOuter.y - startOuter.height/2) <= 1`),
      ).toBe(true);
    }
    await app.send("pinch", { kind: "end", x: -100, y: -100, scale: 4 / 3 });
    await until(`pinchSizes.includes("resizeend") && Math.abs(w.chrome.client.width - startClient.width) <= 1
      && Math.abs(w.chrome.client.height - startClient.height) <= 1`);
    expect(await run("return pinchWheels")).toBe(2);
    expect(await run("return pinchSizes[0]")).toBe("resizestart");
    expect(await run('return pinchSizes.filter(e => e !== "resize").join(",")')).toBe("resizestart,resizeend");
    await app.send("pinch", { ...at, kind: "start", alt: true, scale: 1.2 });
    await app.send("pinch", { ...at, kind: "end", alt: true });
    expect(await run("return pinchWheels")).toBe(3);

    await run("pinchSizes.length = 0");
    await app.send("pinch", { ...at, kind: "start", scale: 0.8 });
    await app.send("pinch", { kind: "cancel", x: -100, y: -100 });
    await until(`pinchSizes.includes("resizeend") && Math.abs(w.chrome.client.width - startClient.width * .8) <= 1`);
    expect(await run('return pinchSizes.filter(e => e !== "resize").join(",")')).toBe("resizestart,resizeend");
    expect(await run("return pinchWheels")).toBe(3);
  } finally {
    await run("w.pinchResize = null");
  }
}, 30_000);
