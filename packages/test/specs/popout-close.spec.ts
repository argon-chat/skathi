// A pop-out closing while the app moves the main window in the same turn, as an app that gives the
// returning panel its room does. The move runs inside the frame, with gpui's App borrowed, and
// Win32 delivers its WM_MOVE/WM_SIZE synchronously: gpui must report them later, not drop them.

import { expect, test } from "bun:test";
import { launch, WAYLAND } from "../src/index";

async function until(what: string, probe: () => Promise<boolean>, ms = 8000): Promise<void> {
  const deadline = Date.now() + ms;
  while (!(await probe())) {
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await Bun.sleep(50);
  }
}

test.skipIf(WAYLAND)(
  "closing a pop-out while the main window moves drops no move or resize",
  async () => {
    const app = await launch({
      app: "popout",
      window: [620, 460],
      label: "popout-close",
      // gpui's own errors reach the log only with SK_LOG.
      env: { SK_LOG: "error" },
    });
    try {
      const popouts = (): Promise<{ title: string }[]> => app.eval("JSON.parse(__sk_window_popouts())");
      await app.eval(`(() => {
        const w = __SK_WINDOW__.appWindow;
        const seen = globalThis.__popoutCloseEvents = { moved: false, widths: [] };
        w.addEventListener("move", () => { seen.moved = true; });
        w.addEventListener("resize", () => { seen.widths.push(Math.round(w.getContentBounds().width)); });
        return "ok";
      })()`);
      for (const width of [660, 700, 640]) {
        await app.locator(".pop").click();
        await until("the palette to open", async () => (await popouts()).some((w) => w.title.startsWith("Palette")));
        await app.eval(`(() => {
          const w = __SK_WINDOW__.appWindow;
          __popoutCloseEvents.moved = false;
          __popoutCloseEvents.widths.length = 0;
          document.querySelector(".back").click();
          w.setContentBounds({ x: w.getContentBounds().x + 10, width: ${width} });
          return "ok";
        })()`);
        await until("the palette to close", async () => (await popouts()).length === 0);
        // X11 lets the window manager choose the final position.
        await until(`the main window to move and resize to ${width}`, () =>
          app.eval(`(() => {
            __SK_WINDOW__.refresh();
            return Math.round(__SK_WINDOW__.appWindow.getContentBounds().width) === ${width}
              && __popoutCloseEvents.moved && __popoutCloseEvents.widths.includes(${width});
          })()`),
        );
      }
      const { entries } = await app.logs(0);
      expect(entries.filter((e) => e.text.includes("RefCell already borrowed")).map((e) => e.text)).toEqual([]);
    } finally {
      await app.close();
    }
  },
  { timeout: 60_000, retry: 0 },
);

test(
  "a cancelled pending pop-out cannot replace its reopened window",
  async () => {
    const app = await launch({ app: "popout", label: "popout-cancel-open", env: { SK_LOG: "error" } });
    try {
      const node = (await app.query(".panel")).nodes[0]?.id;
      if (node === undefined) throw new Error("the panel did not mount");
      const popouts = (): Promise<{ title: string }[]> => app.eval("JSON.parse(__sk_window_popouts())");
      await app.eval(`(() => {
      __sk_window_open(${node}, '{"title":"cancelled","visible":false}', 0, 0);
      __sk_window_close(${node});
      __sk_window_open(${node}, '{"title":"reopened","visible":false}', 0, 0);
      __sk_window_open(${node}, '{"title":"duplicate","visible":false}', 0, 0);
      return "ok";
    })()`);
      await until("the replacement window", async () => (await popouts()).some((w) => w.title === "reopened"));
      expect((await popouts()).map((w) => w.title)).toEqual(["reopened"]);
      await app.eval(`__sk_window_close(${node})`);
      await until("the replacement to close", async () => (await popouts()).length === 0);
      const { entries } = await app.logs(0);
      expect(entries.filter((e) => e.text.includes("RefCell already borrowed"))).toEqual([]);
    } finally {
      await app.close();
    }
  },
  { timeout: 30_000, retry: 0 },
);
