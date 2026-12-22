import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
import { launch } from "../src/index";

setDefaultTimeout(30_000);

const app = await launch({
  app: "packages/test/fixtures/css-motion/src/main.ts",
  window: [640, 440],
  label: "css-motion",
});
afterAll(() => app.close());

async function until<T>(read: () => Promise<T>, matches: (value: T) => boolean): Promise<T> {
  const deadline = Date.now() + 5000;
  let value = await read();
  while (!matches(value) && Date.now() < deadline) {
    await Bun.sleep(16);
    value = await read();
  }
  return value;
}

interface PanelFrame {
  opacity: number;
  translate: number;
  display: string;
  height: number;
}

const frame = `(() => {
  const panel = document.getElementById("panel");
  const css = getComputedStyle(panel);
  return {
    opacity: Number(css.opacity),
    translate: Number.parseFloat(css.translate.split(" ")[1]) || 0,
    display: css.display,
    height: panel.getBoundingClientRect().height,
  };
})()`;
const sample = async (): Promise<PanelFrame> => app.eval(frame);

test("starting-style fades and translates a newly inserted plain DOM panel, and display holds the exit open", async () => {
  const entry: PanelFrame = await app.eval(`(() => {
    const panel = document.createElement("div");
    panel.id = "panel";
    panel.className = "panel";
    panel.textContent = "Draft saved";
    document.getElementById("panel-slot").appendChild(panel);
    return ${frame};
  })()`);
  expect(entry.display).toBe("block");
  expect(entry.opacity).toBeLessThan(0.1);
  expect(entry.translate).toBeGreaterThan(15);

  const mid = await until(sample, (s) => s.opacity > 0.2 && s.height > 0);
  expect(mid.opacity).toBeLessThan(1);
  expect(mid.translate).toBeGreaterThan(0);
  expect((await until(sample, (s) => s.opacity === 1)).translate).toBe(0);

  const exit: PanelFrame = await app.eval(`(() => {
    document.getElementById("panel").setAttribute("hidden", "");
    return ${frame};
  })()`);
  expect(exit.display).toBe("block");
  const fading = await until(sample, (s) => s.opacity < 0.8);
  expect(fading.display).toBe("block");
  expect(fading.height).toBeGreaterThan(0);
  expect((await until(sample, (s) => s.display === "none")).opacity).toBe(0);

  const revealed: PanelFrame = await app.eval(`(() => {
    document.getElementById("panel").removeAttribute("hidden");
    return ${frame};
  })()`);
  expect(revealed.display).toBe("block");
  expect(revealed.opacity).toBeLessThan(0.1);
});

test("transition delays follow the element order and skip text siblings", async () => {
  const values = async (): Promise<[number, number, number][]> =>
    app.eval(`["a", "b", "c"].map((id) => {
      const style = getComputedStyle(document.getElementById(id));
      return [Number.parseFloat(style.transitionDelay), Number(style.zIndex), Math.round(Number.parseFloat(style.rotate))];
    })`);
  expect(await values()).toEqual([
    [0.15, 1, 120],
    [0.3, 2, 240],
    [0.45, 3, 360],
  ]);
  await app.eval(`(() => {
    const tiles = document.getElementById("tiles");
    tiles.insertBefore(document.getElementById("c"), document.getElementById("a"));
    tiles.insertBefore(document.createTextNode(" "), document.getElementById("a"));
    tiles.className = "active";
  })()`);
  expect(await values()).toEqual([
    [0.3, 2, 240],
    [0.45, 3, 360],
    [0.15, 1, 120],
  ]);

  const opacities = async (): Promise<number[]> =>
    app.eval(`["c", "a", "b"].map((id) => Number(getComputedStyle(document.getElementById(id)).opacity))`);
  const first = await until(opacities, (list) => (list[0] ?? 0) > 0.25);
  expect(first[0]).toBeGreaterThan(first[1] ?? 0);
  expect(first[2]).toBeCloseTo(0.2);
});

const shadowOf = (id: string, prop = "boxShadow"): Promise<string> =>
  app.eval(`getComputedStyle(document.getElementById(${JSON.stringify(id)})).${prop}`);
const lengths = (css: string) => [...css.matchAll(/(-?[\d.]+)px/g)].map((m) => Number(m[1]));

test("box-shadow transitions per shadow, pads the shorter list, and snaps when inset differs", async () => {
  expect(await shadowOf("shadow")).toBe("rgb(255, 0, 0) 0px 0px 0px 0px");
  await app.eval(`(document.getElementById("shadow").classList.add("on"), 0)`);
  const mid = await until(
    () => shadowOf("shadow"),
    (css) => (lengths(css)[0] ?? 0) > 3,
  );
  const [x = 0, y = 0, blur = 0, spread = 0] = lengths(mid);
  expect(x).toBeLessThan(10);
  expect(y).toBeCloseTo(2 * x, 0);
  expect(blur).toBeCloseTo(0.8 * x, 0);
  expect(spread).toBeCloseTo(0.4 * x, 0);
  expect(mid).toMatch(/^rgba?\(\d+, 0, \d+(, [\d.]+)?\) [^,]+, rgba\(0, 0, 255, [\d.]+\) [^,]+ inset$/);
  expect(
    await until(
      () => shadowOf("shadow"),
      (css) => !css.includes("rgba"),
    ),
  ).toBe("rgb(0, 0, 255) 10px 20px 8px 4px, rgb(0, 0, 255) 2px 2px 0px 0px inset");

  await app.eval(`(document.getElementById("shadow-inset").classList.add("inset"), 0)`);
  expect(await shadowOf("shadow-inset")).toBe("rgb(255, 0, 0) 0px 0px 0px 0px inset");
});

test("box-shadow and text-shadow interpolate in @keyframes and element.animate()", async () => {
  expect(await shadowOf("glow")).toBe("rgb(128, 0, 128) 0px 0px 10px 5px");
  expect(await shadowOf("ink", "textShadow")).toBe("rgb(128, 0, 128) 5px 0px 2px");
  await app.eval(`(() => {
    const el = document.getElementById("shadow-inset");
    const a = el.animate([{ boxShadow: "0 0 0 0 rgb(255 0 0)" }, { boxShadow: "4px 8px 0 0 rgb(0 0 255)" }], 2000);
    a.pause();
    a.currentTime = 500;
    return 0;
  })()`);
  expect(await shadowOf("shadow-inset")).toBe("rgb(191, 0, 64) 1px 2px 0px 0px");
});

test("animated rings resolve currentColor on the parent", async () => {
  expect(await shadowOf("inherited")).toBe("rgb(255, 0, 0) 0px 0px 0px 8px");
  await app.eval(`(() => {
    const el = document.getElementById("script-ring");
    const a = el.animate([{ boxShadow: "0 0 0 4px currentColor" }, { boxShadow: "0 0 0 12px blue" }], 2000);
    a.pause();
    a.currentTime = 1000;
    return 0;
  })()`);
  expect(await shadowOf("script-ring")).toBe("rgb(128, 0, 128) 0px 0px 0px 8px");
});

test("a spring turned around in flight carries on before it comes back, and ends when it has settled", async () => {
  await app.eval(`(() => {
    const slider = document.getElementById("slider");
    const home = slider.getBoundingClientRect().left;
    const read = () => slider.getBoundingClientRect().left - home;
    const run = (globalThis.springRun = { turn: null, peak: 0, first: null, elapsed: 0, end: null, cancelled: 0, x: 0 });
    let before = performance.now();
    slider.addEventListener("transitioncancel", () => run.cancelled++);
    slider.addEventListener("transitionend", (event) => (run.end = event.elapsedTime));
    slider.classList.add("on");
    const step = () => {
      const now = performance.now();
      run.x = read();
      if (run.turn === null && run.x > 100) {
        slider.classList.remove("on");
        run.turn = run.x;
        run.first = read();
        run.elapsed = (performance.now() - before) / 1000;
      }
      before = now;
      if (run.turn !== null) run.peak = Math.max(run.peak, run.x);
      if (run.end === null) requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
    return 0;
  })()`);
  interface Run {
    turn: number;
    first: number;
    /** From the frame before the one that turned it, so no less than the time between the two places. */
    elapsed: number;
    peak: number;
    end: number | null;
    cancelled: number;
  }
  const read = (): Promise<Run> => app.eval("globalThis.springRun");
  const run = await until(read, (r) => r.end !== null);
  // spring() over 1s and 400px: x = 400 (1 - (1 + u) e^-u) with u = omega t, fastest at u = 1.
  const omega = 2 * Math.PI;
  expect(run.first).toBeGreaterThan(run.turn - 1);
  expect(run.first).toBeLessThan(run.turn + ((400 * omega) / Math.E) * run.elapsed + 1);
  let u = 0;
  while (u < 10 && 400 * (1 - (1 + u) * Math.exp(-u)) < run.first) u += 0.001;
  const speed = 400 * omega * u * Math.exp(-u);
  // Sent back to 0 with that speed: x = (first + push t) e^(-omega t), highest where its slope is 0.
  const push = speed + omega * run.first;
  const top = speed / (omega * push);
  const rise = (run.first + push * top) * Math.exp(-omega * top) - run.first;
  expect(run.peak - run.first).toBeGreaterThan(rise * 0.6);
  expect(run.peak - run.first).toBeLessThan(rise + 2);
  expect(run.cancelled).toBe(1);
  expect(run.end).toBeGreaterThan(1);
  expect(run.end).toBeLessThan(3);
  expect(await app.eval("springRun.x")).toBeCloseTo(0, 0);
});

test("spring() is known to CSS.supports(), getComputedStyle() and animate()", async () => {
  const answers = await app.eval(`(() => {
    const slider = document.getElementById("slider");
    const animation = slider.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 400, easing: "spring(0.3)" });
    const { duration, endTime } = animation.effect.getComputedTiming();
    animation.cancel();
    let refused = "";
    try { slider.animate([{ opacity: 0 }], { duration: 400, easing: "spring(2)" }); } catch (error) { refused = error.name; }
    return [
      CSS.supports("transition", "transform 400ms spring(0.3)"),
      CSS.supports("transition-timing-function", "spring(1 170 26)"),
      CSS.supports("animation-timing-function", "spring(1)"),
      getComputedStyle(slider).transitionTimingFunction,
      duration > 400 && duration === endTime,
      refused,
    ];
  })()`);
  expect(answers).toEqual([true, true, false, "spring()", true, "TypeError"]);
});
