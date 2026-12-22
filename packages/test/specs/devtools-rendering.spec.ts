import { afterAll, expect, test } from "bun:test";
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

const until = async <T>(read: () => Promise<T>, ok: (value: T) => boolean): Promise<T> => {
  const deadline = Date.now() + 8000;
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

test.if(WINDOWS || MACOS)(
  "a device pixel ratio changes what is drawn and seen, not the window",
  async () => {
    await ui.wait((s) => s.rows.length > 0);
    await ui.action("panel", { panel: "Elements" });
    const display: number = await app.eval("devicePixelRatio");
    const css = await box(".square");
    const size = await app.eval("[innerWidth, innerHeight, outerWidth, outerHeight, screen.width].join()");
    const native = await capture("print_window");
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
    const centre = [css.x + css.width / 2, css.y + css.height / 2] as const;
    expect(scaled.at(Math.round(centre[0] * 3), Math.round(centre[1] * 3))).toEqual([0, 90, 200]);
    // The window on the screen: the same size, with the square where it was.
    const shown = await until(
      () => capture("print_window"),
      (p) => p.width === native.width,
    );
    expect(shown.height).toBe(native.height);
    const edge = (p: typeof shown) => {
      const y = Math.round(centre[1] * display);
      const blue = (x: number) => {
        const [r, , b] = p.at(x, y);
        return b > 150 && r < 90;
      };
      let from = Math.round(centre[0] * display);
      let to = from;
      while (blue(from - 1)) from--;
      while (blue(to + 1)) to++;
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
