import { afterAll, beforeEach, expect, test } from "bun:test";
import { join } from "node:path";
import { artifactPath, launch, MACOS, readPng, REPO, WINDOWS } from "../src/index";
import { controls } from "./_native-inspector";

const app = await launch({ app: "packages/test/fixtures/devtools-rendering/src/main.ts", label: "dtr-target" });
const inspector = await launch({ app: "devtools", inspector: app, label: "dtr-ui" });
const ui = controls(inspector);

afterAll(async () => {
  await inspector.close();
  await app.close();
});

const until = async <T>(read: () => Promise<T>, ok: (value: T) => boolean, ms = 8000): Promise<T> => {
  const deadline = Date.now() + ms;
  for (;;) {
    const value = await read();
    if (ok(value)) return value;
    if (Date.now() > deadline) throw new Error(`timed out; last value: ${JSON.stringify(value)}`);
    await Bun.sleep(50);
  }
};
const ratio = (): Promise<string> => app.eval('document.querySelector(".ratio").textContent');
const emulate = (args: Record<string, unknown>) => ui.action("tool", { request: { cmd: "emulate", ...args } });
const capture = async (backend: "render_to_image" | "print_window") =>
  readPng(await app.screenshot(artifactPath("dtr", "png"), backend));
const box = (selector: string): Promise<{ x: number; y: number; width: number; height: number }> =>
  app.eval(
    `(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); ` +
      "return { x: r.x, y: r.y, width: r.width, height: r.height }; })()",
  );

type Shot = Awaited<ReturnType<typeof capture>>;
/**
 * The window on the screen, once `current` holds for it. macOS can keep an older picture of a covered window, or none,
 * until the window draws again. One in sight has to show its frame by itself.
 */
const onScreen = async (current: (shot: Shot) => boolean): Promise<Shot> => {
  const deadline = Date.now() + 8000;
  for (let turn = 0; ; turn++) {
    const shot = await capture("print_window");
    if (current(shot)) return shot;
    const covered = (await app.send("windows", { native: true })).windows[0].native?.occlusion_state_visible === false;
    if (Date.now() > deadline)
      throw new Error(`the window on the screen does not show its last frame (covered: ${covered})`);
    if (covered) await app.eval(`document.querySelector(".group").style.opacity = ${turn % 2 ? 0.6 : 0.61}; 0`);
    await Bun.sleep(50);
  }
};
const pin = (on: boolean) => app.eval(`__SK_WINDOW__.appWindow.alwaysOnTop = ${on}; 0`);

// A test that failed midway leaves its emulation on, and in a low window the next ones would fail for it.
beforeEach(async () => {
  await app.send("emulate", { reset: true });
  if (MACOS) await pin(false);
  await until(
    () => app.eval('document.querySelector(".group").getBoundingClientRect().bottom < innerHeight'),
    (inView) => inView === true,
    4000,
  );
});

test.if(WINDOWS || MACOS)(
  "a device pixel ratio changes what is drawn and seen, not the window",
  async () => {
    await ui.wait((s) => s.rows.length > 0);
    await ui.action("panel", { panel: "Elements" });
    const display: number = await app.eval("devicePixelRatio");
    const css = await box(".square");
    const centre = [css.x + css.width / 2, css.y + css.height / 2] as const;
    const blue = (p: Shot, x = Math.round(centre[0] * display)) => {
      const [r, , b] = p.at(x, Math.round(centre[1] * display));
      return b > 150 && r < 90;
    };
    const size = await app.eval("[innerWidth, innerHeight, outerWidth, outerHeight, screen.width].join()");
    if (MACOS) await pin(true);
    const native = await onScreen(blue);
    const drawn = await capture("render_to_image");

    await emulate({ dpr: 3 });
    await until(ratio, (r) => r === "3 dense");
    expect((await ui.wait((s) => s.emulation?.dpr === 3)).emulation!.displayDpr).toBe(display);
    expect(await app.eval("[innerWidth, innerHeight, outerWidth, outerHeight, screen.width].join()")).toBe(size);
    await until(
      () => app.eval('getComputedStyle(document.querySelector(".ratio")).width'),
      (w) => w === "300px",
    );
    expect(await box(".square")).toEqual(css);

    const scaled = await capture("render_to_image");
    expect(Math.abs(scaled.width - (drawn.width / display) * 3)).toBeLessThanOrEqual(2);
    expect(scaled.at(Math.round(centre[0] * 3), Math.round(centre[1] * 3))).toEqual([0, 90, 200]);
    // The window on the screen: the same size, with the square where it was.
    const text = await box(".ratio");
    const retold = (p: Shot) => {
      for (let y = Math.ceil(text.y * display); y < (text.y + text.height) * display; y++)
        for (let x = Math.ceil(text.x * display); x < (text.x + text.width) * display; x++)
          if (p.at(x, y).some((v, i) => Math.abs(v - native.at(x, y)[i]!) > 60)) return true;
      return false;
    };
    const shown = await onScreen((p) => p.width === native.width && blue(p) && retold(p));
    expect(shown.height).toBe(native.height);
    const edge = (p: Shot) => {
      let from = Math.round(centre[0] * display);
      let to = from;
      while (blue(p, from - 1)) from--;
      while (blue(p, to + 1)) to++;
      return [from, to];
    };
    const [before, after] = [edge(native), edge(shown)];
    expect(before[1]! - before[0]!).toBeGreaterThan(css.width * display - 3);
    expect(Math.abs(after[0]! - before[0]!)).toBeLessThanOrEqual(1);
    expect(Math.abs(after[1]! - before[1]!)).toBeLessThanOrEqual(1);

    await app.send("click", { selector: ".press" });
    await until(
      () => app.eval('document.querySelector(".press").textContent'),
      (t) => String(t).includes("Pressed 1"),
    );

    await emulate({ dpr: 1.25 });
    await until(ratio, (r) => r === "1.25 plain");
    await emulate({ dpr: 40 });
    await ui.wait((s) => s.errors[5] !== null);
    expect(await ratio()).toBe("1.25 plain");
  },
  60000,
);

test.if(WINDOWS || MACOS)(
  "a window grown past the largest surface is drawn at a lower ratio",
  async () => {
    const LARGEST = 16384;
    const state = (): Promise<[number, number, number]> =>
      app.eval("[devicePixelRatio, innerWidth, innerHeight]") as never;
    await emulate({ dpr: 0 });
    await emulate({ width: 600, height: 200 });
    const [display, width] = await until(state, ([, w]) => Math.abs(w - 600) <= 2);
    await emulate({ width: 8000, height: 200, dpr: 5 });
    await ui.wait((s) => s.errors[5] !== null);
    expect((await state()).slice(0, 2)).toEqual([display, width]);

    await emulate({ dpr: 5 });
    await until(state, ([dpr]) => dpr === 5);
    // How far it grows is the display's to say.
    await emulate({ width: 8000, height: 200 });
    const [dpr, wide, high] = await until(state, ([, w]) => w > width + 100);
    expect(dpr).toBeCloseTo(Math.min(5, LARGEST / wide), 2);
    const drawn = await capture("render_to_image");
    expect(Math.abs(drawn.width - wide * dpr)).toBeLessThanOrEqual(2);
    expect(Math.abs(drawn.height - high * dpr)).toBeLessThanOrEqual(2);

    await emulate({ width: 600, height: 200 });
    await until(state, ([dpr]) => dpr === 5);
    await emulate({ width: 0, height: 0, dpr: 0 });
    await until(state, ([dpr, w]) => dpr === display && w !== 600);
  },
  60000,
);

test.if(WINDOWS)(
  "a menu window opens at the same place and size under an emulated ratio",
  async () => {
    type Popup = { kind: string; scale: number; screen: Record<string, number> };
    const popups = async (): Promise<Popup[]> =>
      (await app.send("windows")).windows.filter((w: Popup) => w.kind === "popup");
    const popup = async () => {
      await app.eval(
        'document.querySelector(".press").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: 60, clientY: 90 })); 0',
      );
      const found = await until(
        async () => (await popups())[0],
        (w) => w !== undefined,
      );
      await app.press("Escape");
      await until(popups, (open) => open.length === 0);
      return found!;
    };
    await emulate({ dpr: 0 });
    await ui.wait((s) => s.emulation?.displayDpr === undefined);
    const plain = await popup();
    await emulate({ dpr: 2.5 });
    await until(ratio, (r) => r.startsWith("2.5"));
    // The first is the warm window of the menu before; past its 2 s idle life a new one is made.
    for (const wait of [0, 2500]) {
      await Bun.sleep(wait);
      const scaled = await popup();
      expect(scaled.scale).toBe(2.5);
      expect(scaled.screen).toEqual(plain.screen);
    }
  },
  60000,
);

type Rgb = readonly [number, number, number];
const REPAINTED: Rgb = [47, 191, 113];
const SHIFTED: Rgb = [139, 92, 246];
const PRERENDERED: Rgb = [255, 159, 28];
const BACKDROP: Rgb = [34, 184, 207];
const POINTER: Rgb = [76, 141, 255];
const near = (a: readonly number[], b: Rgb) => b.every((v, i) => Math.abs(v - a[i]!) < 40);
/** The pixel in the middle of a box's left edge, where an outline is. */
const edgeOf = async (selector: string) => {
  const b = await box(selector);
  const scale: number = await app.eval("devicePixelRatio");
  return (await capture("render_to_image")).at(Math.ceil(b.x * scale), Math.round((b.y + b.height / 2) * scale));
};
const overlay = async (name: string, key: "paint" | "shifts" | "layers" | "hits" | "meter", on: boolean) => {
  await ui.palette(name);
  await ui.wait((s) => s.rendering?.[key] === on);
};

test("borders, hit-test boxes and the meter cover the window and leave no trace", async () => {
  await emulate({ dpr: 0 });
  await until(ratio, (r) => !r.startsWith("2.5"));
  const clean = await capture("render_to_image");

  await overlay("Toggle layer borders", "layers", true);
  expect(near(await edgeOf(".glass"), BACKDROP)).toBe(true);
  // The layer of `.group` is outlined where it paints, not where it may.
  expect(near(await edgeOf(".a"), PRERENDERED)).toBe(true);
  const plain = await edgeOf(".press");
  expect(near(plain, POINTER)).toBe(false);
  await overlay("Toggle hit-test boxes", "hits", true);
  expect(near(await edgeOf(".press"), POINTER)).toBe(true);
  expect(near(await edgeOf(".ratio"), POINTER)).toBe(false);

  await overlay("Toggle frame meter", "meter", true);
  const corner = (p: typeof clean) => p.at(p.width - 40, p.height - 20);
  expect(corner(await capture("render_to_image"))).not.toEqual(corner(clean));

  await overlay("Toggle layer borders", "layers", false);
  await overlay("Toggle hit-test boxes", "hits", false);
  await overlay("Toggle frame meter", "meter", false);
  const after = await capture("render_to_image");
  let different = 0;
  for (let y = 0; y < clean.height; y += 2)
    for (let x = 0; x < clean.width; x += 2)
      if (clean.at(x, y).some((v, i) => Math.abs(v - after.at(x, y)[i]!) > 2)) different++;
  expect(different).toBe(0);
}, 60000);

test("a repaint and a layout shift flash where they happened, then fade", async () => {
  // A flash lasts 0.4 s, which a capture can miss: the change is made again until one shows.
  const flashes = async (change: (on: boolean) => string, selector: string, color: Rgb) => {
    let on = false;
    await until(
      async () => {
        await app.eval(change((on = !on)));
        return edgeOf(selector);
      },
      (pixel) => near(pixel, color),
    );
  };
  await overlay("Toggle paint flashing", "paint", true);
  await flashes((on) => `setTint(${on}); 0`, ".square", REPAINTED);
  expect(near(await edgeOf(".glass-row"), REPAINTED)).toBe(false);
  await Bun.sleep(600);
  expect(near(await edgeOf(".square"), REPAINTED)).toBe(false);
  await overlay("Toggle paint flashing", "paint", false);

  await overlay("Toggle layout shift regions", "shifts", true);
  await flashes((on) => `setPushed(${on}); 0`, ".glass-row", SHIFTED);
  expect(near(await edgeOf(".square"), SHIFTED)).toBe(false);
  await Bun.sleep(600);
  expect(near(await edgeOf(".glass-row"), SHIFTED)).toBe(false);
  await overlay("Toggle layout shift regions", "shifts", false);
}, 60000);

// Elsewhere the app's frames go on while it is idle.
test.if(WINDOWS)(
  "overlays draw no frames of the app",
  async () => {
    const frames = async (): Promise<number> => (await app.send("perf")).frames;
    const all = { paint: true, shifts: true, layers: true, hits: true, meter: true };
    await app.eval("setTint(false); 0");
    await ui.action("tool", { request: { cmd: "rendering", ...all } });
    await ui.wait((s) => s.rendering?.meter === true && s.rendering.paint);
    // The app draws a few frames of its own as it settles and when another window uncovers it; an
    // overlay that causes any never stops.
    await until(
      async () => {
        const before = await frames();
        await Bun.sleep(1200);
        return (await frames()) - before;
      },
      (drawn) => drawn === 0,
      30000,
    );
  },
  45000,
);

test.if(WINDOWS || MACOS)(
  "the ratio goes back to the display's when the inspector disconnects",
  async () => {
    await emulate({ dpr: 0 });
    const display = await until(ratio, (r) => !r.startsWith("2.5"));
    await emulate({ dpr: 3 });
    await until(ratio, (r) => r === "3 dense");
    await inspector.close();
    await until(ratio, (r) => r === display);

    const ctl = Bun.spawn(
      [
        process.execPath,
        join(REPO, "packages/cli/devtools/ctl.ts"),
        "--dist",
        app.slotDir,
        "--hold",
        "emulate",
        "--dpr",
        "3",
      ],
      { stdout: "ignore", stderr: "ignore", windowsHide: true },
    );
    await until(ratio, (r) => r === "3 dense");
    await Bun.sleep(300);
    expect(await ratio()).toBe("3 dense");
    ctl.kill();
    await until(ratio, (r) => r === display);
  },
  30000,
);

test("overlays go with the connection that asked for them", async () => {
  await inspector.close();
  await app.send("rendering", { hits: true });
  await until(
    () => app.send("rendering"),
    (r) => !r.meter && !r.paint,
  );
  expect((await app.send("rendering")).hits).toBe(true);
  expect((await app.send("rendering", { hits: false })).window).toBeUndefined();
}, 30000);
