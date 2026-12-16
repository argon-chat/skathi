// A context menu in a pop-out: `focusable={false}`, `taskbar={false}` and placed with `mapFromMain()`.
// On macOS the clicks are AppKit events queued on the app (`__sk_window_post_mouse`), so they pass
// through NSApplication and NSWindow, where key state is decided. Key and main state need an active
// app, so on macOS the host is first started allowed to take the foreground; where the session does
// not let it (a locked screen), it is started again in the background and those specs skip.

import { afterAll, describe, expect, test } from "bun:test";
import { launch, MACOS, WINDOWS, type LaunchOptions, type SkApp } from "../src/index";

const options: LaunchOptions = { app: "packages/test/fixtures/popout-menu/src/main.ts", label: "popout-menu" };

if (MACOS || WINDOWS) {
  let app: SkApp = await launch(MACOS ? { ...options, env: { SK_WINDOW_FOCUS: "normal" } } : options);
  afterAll(() => app.close());

  const T = 30_000;
  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

  type Popout = {
    node: number;
    title: string;
    shown: boolean;
    foreground: boolean;
    ownedByMain: boolean;
    rect: [number, number, number, number] | null;
    mainRect: [number, number, number, number] | null;
  };
  type Native = { is_key_window: boolean; is_main_window: boolean } & Record<string, unknown>;
  type Rect = { x: number; y: number; width: number; height: number };

  const popouts = (): Promise<Popout[]> => app.eval("JSON.parse(__sk_window_popouts())");
  const menu = async () => (await popouts()).find((p) => p.title === "Menu");
  const state = <T>(js: string): Promise<T> => app.eval(`(() => { const M = __SK_TEST_MENU__; return ${js}; })()`);
  const set = async (js: string) => {
    await app.eval(`(() => { const S = __SK_TEST_MENU__.S; ${js}; return "ok"; })()`);
    await sleep(400);
  };
  async function until<V>(what: string, probe: () => Promise<V>, ms = 8000): Promise<NonNullable<V>> {
    const deadline = Date.now() + ms;
    for (;;) {
      const v = await probe();
      if (v) return v;
      if (Date.now() > deadline) {
        const { windows } = await app.send("windows", { native: true });
        const states = (windows as { kind: string; title: string; native?: Native }[]).map(
          ({ kind, title, native: n }) => ({
            kind,
            title,
            window: n?.window_number,
            content: n?.content_window_number,
            key: n?.is_key_window,
            canBecomeKey: n?.can_become_key,
            visible: n?.is_visible,
            activeSpace: n?.is_on_active_space,
            panel: n?.workspace_panel,
            level: n?.level,
          }),
        );
        throw new Error(
          `timed out waiting for ${what} (last: ${JSON.stringify(v)}; windows: ${JSON.stringify(states)}; popouts: ${JSON.stringify(await popouts())})`,
        );
      }
      await sleep(50);
    }
  }
  async function nativeWindows() {
    const { windows } = await app.send("windows", { native: true });
    return windows as { kind: string; title: string; native?: Native }[];
  }
  async function native(kind: "main" | "Menu" | "Control"): Promise<Native> {
    const w = (await nativeWindows()).find((w) => (kind === "main" ? w.kind === "main" : w.title === kind));
    if (!w?.native) throw new Error(`no native state for ${kind}`);
    return w.native;
  }
  async function press(node: number, selector: string, click: boolean): Promise<void> {
    const box = await app.locator(selector).boundingBox();
    const [x, y] = [box.x + box.w / 2, box.y + box.h / 2];
    const sent = MACOS
      ? await app.eval(`__sk_window_post_mouse(${node}, ${x}, ${y}, "${click ? "click" : "move"}")`)
      : await app.eval(`__sk_window_click(${node}, ${x}, ${y})`);
    expect(sent).toBe(true);
  }
  /** macOS: whether the session lets the app be active, which key and main state need; a locked screen does not. */
  async function becomesActive(): Promise<boolean> {
    const deadline = Date.now() + 3000;
    while (Date.now() < deadline) {
      if ((await native("main")).is_key_window) return true;
      await sleep(100);
    }
    return false;
  }
  const ACTIVE = MACOS && (await becomesActive());
  if (MACOS && !ACTIVE) {
    await app.close();
    app = await launch(options);
  }
  const placed = async () => {
    await state("M.placeBelow() && 'ok'");
    return until("the menu to be shown", async () => {
      const m = await menu();
      return m?.shown ? m : null;
    });
  };

  describe("pop-out menu", () => {
    test(
      "mapFromMain() answers for the hidden menu, and placing by it puts the menu under the anchor",
      async () => {
        const before = await until("the menu to map the anchor", () => state<Rect | null>("M.map()"));
        expect(before.width).toBe(100);
        expect(before.height).toBe(24);
        await placed();
        const after = await until("the menu to be moved", async () => {
          const r = await state<Rect | null>("M.map()");
          return r && Math.abs(r.x) <= 1 && Math.abs(r.y + 24) <= 1 ? r : null;
        });
        expect(after.width).toBe(100);
        if (MACOS) {
          const m = (await menu())!;
          const anchor = await app.locator("#anchor").boundingBox();
          expect(Math.abs(m.rect![0] - m.mainRect![0] - anchor.x)).toBeLessThanOrEqual(1);
        }
      },
      T,
    );

    test(
      "the menu belongs to the main window and is never the foreground window",
      async () => {
        const m = (await menu())!;
        expect(m.ownedByMain).toBe(true);
        expect(m.foreground).toBe(false);
        if (MACOS) {
          const n = await native("Menu");
          expect(n.nonactivating_panel).toBe(true);
          expect(n.can_become_key).toBe(false);
          expect(n.can_become_main).toBe(false);
          expect(n.level).toBe(0);
        }
      },
      T,
    );

    test.skipIf(!MACOS)(
      "a click goes through AppKit to the menu, which does not become key and causes no blur",
      async () => {
        const blurs = await state<number>("M.S.blurs");
        const node = (await menu())!.node;

        await press(node, ".item.two", true);
        await until("the click to land", async () => (await state<number>("M.S.clicks")) === 1);
        expect(await state<string>("M.S.picked")).toBe("two");

        await sleep(300);
        expect((await native("Menu")).is_key_window).toBe(false);
        expect(await state<number>("M.S.blurs")).toBe(blurs);
      },
      T,
    );

    test.skipIf(!ACTIVE)(
      "the main window stays key and main through a click in the menu",
      async () => {
        const blurs = await state<number>("M.S.blurs");
        await press((await menu())!.node, ".item.one", true);
        await until("the click to land", async () => (await state<string>("M.S.picked")) === "one");
        await sleep(300);
        const main = await native("main");
        expect(main.is_key_window).toBe(true);
        expect(main.is_main_window).toBe(true);
        expect(await state<number>("M.S.blurs")).toBe(blurs);
        expect(await app.eval("document.hasFocus()")).toBe(true);
      },
      T,
    );

    test(
      "hover follows the pointer in the menu while it is not the active window",
      async () => {
        await app.locator(".item.one").hover();
        await until("hover on the first item", async () => (await state<string>("M.S.hovered")) === "one");
        await app.locator(".item.two").hover();
        await until("hover on the second item", async () => (await state<string>("M.S.hovered")) === "two");
        if (MACOS) expect((await native("Menu")).is_key_window).toBe(false);
      },
      T,
    );

    test.skipIf(!MACOS)(
      "the menu moves with the main window",
      async () => {
        const m = (await menu())!;
        const [dx, dy] = [40, 30];
        await app.eval(
          `(() => { const b = __SK_WINDOW__.appWindow.getBounds(); __SK_WINDOW__.appWindow.setBounds({ x: b.x + ${dx}, y: b.y + ${dy}, width: b.width, height: b.height }); return "ok"; })()`,
        );
        const moved = await until("the main window to move", async () => {
          const n = await menu();
          return n && Math.abs(n.mainRect![0] - m.mainRect![0] - dx) <= 1 ? n : null;
        });
        expect(Math.abs(moved.mainRect![1] - m.mainRect![1] - dy)).toBeLessThanOrEqual(1);
        expect(Math.abs(moved.rect![0] - m.rect![0] - dx)).toBeLessThanOrEqual(1);
        expect(Math.abs(moved.rect![1] - m.rect![1] - dy)).toBeLessThanOrEqual(1);
        const r = await state<Rect>("M.map()");
        expect(Math.abs(r.x)).toBeLessThanOrEqual(1);
        expect(Math.abs(r.y + 24)).toBeLessThanOrEqual(1);
      },
      T,
    );

    test.skipIf(!MACOS)(
      "the menu hides and comes back with the main window, minimized or hidden",
      async () => {
        for (const [away, back] of [
          ["minimize", "restore"],
          ["hide", "show"],
        ]) {
          await app.eval(`__SK_WINDOW__.appWindow.${away}(), "ok"`);
          await until(`the menu to go with ${away}()`, async () => (await menu())?.shown === false);
          await app.eval(`__SK_WINDOW__.appWindow.${back}(), "ok"`);
          const shown = await until(
            `the menu to come back with ${back}()`,
            async () => {
              const m = await menu();
              return m?.shown ? m : null;
            },
            15_000,
          );
          expect(shown.ownedByMain).toBe(true);
        }
      },
      T,
    );

    test.skipIf(!MACOS)(
      "a hidden menu leaves the main window and stays hidden when the main window is shown again",
      async () => {
        await set("S.visible = false");
        const hidden = await until("the menu to hide", async () => {
          const m = await menu();
          return m && !m.shown ? m : null;
        });
        expect(hidden.ownedByMain).toBe(false);
        await app.eval('__SK_WINDOW__.appWindow.minimize(), "ok"');
        await sleep(800);
        await app.eval('__SK_WINDOW__.appWindow.restore(), "ok"');
        await until("the main window to be back", async () => (await native("main")).is_visible === true, 15_000);
        await sleep(500);
        expect((await menu())!.shown).toBe(false);
        await set("S.visible = true");
        const shown = await until("the menu to be shown again", async () => {
          const m = await menu();
          return m?.shown && m.ownedByMain ? m : null;
        });
        expect(shown.ownedByMain).toBe(true);
      },
      T,
    );

    for (const during of [true, false]) {
      test.skipIf(!MACOS)(
        during
          ? "shown as the main window enters fullscreen, the menu joins it and leaves with it"
          : "shown while the main window is in fullscreen, the menu joins it and leaves with it",
        async () => {
          const fullscreen = async (on: boolean) => {
            await app.eval(`(() => {
            const w = __SK_WINDOW__.appWindow;
            globalThis.__menuFullscreen = null;
            const changed = () => {
              if (w.isFullscreen() !== ${on}) return;
              w.removeEventListener("fullscreenchange", changed);
              globalThis.__menuFullscreen = w.isFullscreen();
            };
            w.addEventListener("fullscreenchange", changed);
            w.setFullscreen(${on});
            if (${on && during}) __SK_TEST_MENU__.S.visible = true;
            return "ok";
          })()`);
            await until(
              `fullscreenchange (${on})`,
              async () => (await app.eval("globalThis.__menuFullscreen")) === on,
              15_000,
            );
          };
          const joined = () =>
            until(
              "the shown child to share the main window's Space",
              async () => {
                const child = await menu();
                if (!child?.shown || !child.ownedByMain) return null;
                const windows = await nativeWindows();
                const main = windows.find((w) => w.kind === "main")?.native?.is_on_active_space;
                const popup = windows.find((w) => w.title === "Menu")?.native;
                // A session that does not switch to the fullscreen Space reports both off it.
                if (typeof main !== "boolean" || !popup?.is_visible || popup.is_on_active_space !== main) return null;
                return { child, main, popup: popup.is_on_active_space };
              },
              15_000,
            );
          await state("M.S.visible = false");
          await until("the menu to detach", async () => {
            const m = await menu();
            return m && !m.shown && !m.ownedByMain;
          });
          try {
            await fullscreen(true);
            if (!during) await state("M.S.visible = true");
            const { child, main, popup } = await joined();
            expect(child.foreground).toBe(false);
            expect(popup).toBe(main);
          } finally {
            await fullscreen(false);
          }
          const { child: after } = await joined();
          expect(after.shown).toBe(true);
          expect(after.ownedByMain).toBe(true);
        },
        60_000,
      );
    }

    test(
      "closing the menu window leaves the main window working",
      async () => {
        await set("S.menuOpen = false");
        await until("the menu to be gone", async () => (await menu()) === undefined);
        if (MACOS) {
          await app.eval('__SK_WINDOW__.appWindow.minimize(), "ok"');
          await sleep(800);
          await app.eval('__SK_WINDOW__.appWindow.restore(), "ok"');
          await until("the main window to be back", async () => (await native("main")).is_visible === true, 15_000);
        }
        await set("S.menuOpen = true");
        await until("the menu to exist again", async () => (await menu()) !== undefined);
      },
      T,
    );

    test(
      "initial and live bounds describe the same client rectangle",
      async () => {
        await set("S.control = true");
        try {
          const bounds = () => state<Rect | null>("M.controlBounds()");
          const rect = await until("control client rectangle", bounds);
          for (const [actual, expected] of [
            [rect.x, 420],
            [rect.y, 160],
            [rect.width, 160],
            [rect.height, 100],
          ] as const) {
            expect(Math.abs(actual - expected)).toBeLessThanOrEqual(1);
          }
          await set("S.controlBounds = { ...S.controlBounds, y: 200 }");
          await until("the client move event", async () => {
            const event = await state<Rect | null>("M.S.moved");
            return event && Math.abs(event.y - 200) <= 1;
          });
          const moved = (await bounds())!;
          expect(Math.abs(moved.y - 200)).toBeLessThanOrEqual(1);
          await set("S.control = false");
          await set("S.controlBounds = { ...S.moved }; S.control = true");
          const reopened = await until("reopened client rectangle", bounds);
          expect(Math.abs(reopened.x - moved.x)).toBeLessThanOrEqual(1);
          expect(Math.abs(reopened.y - moved.y)).toBeLessThanOrEqual(1);
        } finally {
          await set("S.control = false");
        }
      },
      T,
    );

    test.skipIf(!MACOS)(
      "a shown child follows the main window into and out of its workspace panel",
      async () => {
        await set("S.visible = true; S.controlOnTop = true; S.control = true");
        const child = () => popouts().then((items) => items.find((item) => item.title === "Control"));
        await until("attached child", async () => (await child())?.ownedByMain);
        try {
          expect((await native("Control")).level).toBe(3);
          await set("S.controlShadow = false");
          expect((await native("Control")).has_shadow).toBe(false);
          await set("S.controlShadow = true");
          expect((await native("Control")).has_shadow).toBe(true);
          if (ACTIVE) {
            await state("M.focusControl()");
            await until("the child to take key", async () => (await native("Control")).is_key_window);
          }
          for (const on of [true, false]) {
            await app.eval(
              `{ const w = __SK_WINDOW__.appWindow; w.visibleOnAllWorkspaces = ${on}; w.alwaysOnTop = ${on}; }`,
            );
            await until(`the child attached after switching workspace panel ${on ? "on" : "off"}`, async () => {
              const m = await child();
              return m?.shown && m.ownedByMain && (await native("main")).workspace_panel === on;
            });
            if (ACTIVE) expect((await native("Control")).is_key_window).toBe(true);
            expect((await native("Control")).level).toBe(3);
            expect((await menu())?.ownedByMain).toBe(true);
            expect((await native("Menu")).level).toBe((await native("main")).level);
          }
        } finally {
          await app.eval(
            "__SK_WINDOW__.appWindow.alwaysOnTop = false; __SK_WINDOW__.appWindow.visibleOnAllWorkspaces = false",
          );
          await set("S.control = false; S.controlOnTop = false; S.controlShadow = true");
        }
      },
      T,
    );

    test.skipIf(!MACOS)(
      "a hidden owner and its child stay hidden across both workspace mode changes and reappear together",
      async () => {
        await set("S.visible = true; S.control = true; S.controlVisible = true");
        await until("the menu attached to the main window", async () => (await menu())?.ownedByMain);
        const w = "__SK_WINDOW__.appWindow";
        try {
          for (const on of [true, false]) {
            await until(
              "the control attached before hiding the group",
              async () => (await popouts()).find((p) => p.title === "Control")?.ownedByMain,
            );
            await app.eval(`${w}.hide(); "ok"`);
            await until(
              `both AppKit windows hidden before switching workspace panel ${on ? "on" : "off"}`,
              async () => (await native("main")).is_visible === false && (await native("Menu")).is_visible === false,
            );
            await app.eval(`${w}.visibleOnAllWorkspaces = ${on}; ${w}.alwaysOnTop = ${on}; "ok"`);
            await until(
              `the hidden owner level to become ${on ? 3 : 0}`,
              async () => (await native("main")).level === (on ? 3 : 0),
            );
            expect((await native("main")).is_visible).toBe(false);
            expect((await native("Menu")).is_visible).toBe(false);
            expect((await menu())?.ownedByMain).toBe(true);
            // Both children went away with the owner, but an explicit hide cancels the control's return.
            await set("S.controlVisible = false");
            expect((await popouts()).find((p) => p.title === "Control")?.ownedByMain).toBe(false);
            await app.eval(`${w}.show(); "ok"`);
            await until(`the shown child attached after switching workspace panel ${on ? "on" : "off"}`, async () => {
              const parent = await native("main");
              return (
                parent.is_visible &&
                parent.workspace_panel === on &&
                (await native("Menu")).is_visible &&
                (await menu())?.ownedByMain
              );
            });
            expect((await native("Menu")).level).toBe((await native("main")).level);
            expect((await native("Control")).is_visible).toBe(false);
            await set("S.controlVisible = true");
          }
        } finally {
          await app.eval(`${w}.show(); ${w}.alwaysOnTop = false; ${w}.visibleOnAllWorkspaces = false; "ok"`);
          await set("S.control = false; S.controlVisible = true");
        }
      },
      T,
    );

    // A posted click does not move key on the hosted runner, so there the test above proves only that
    // the click lands. SK_TEST_REAL_INPUT=1 runs this control where clicks are real.
    test.skipIf(!ACTIVE || !process.env.SK_TEST_REAL_INPUT)(
      "control: the same posted click on a focusable pop-out does take key from the main window",
      async () => {
        await set("S.control = true");
        const control = await until("the control window", async () => {
          const c = (await popouts()).find((p) => p.title === "Control");
          return c?.shown ? c : null;
        });
        const blurs = await state<number>("M.S.blurs");
        await press(control.node, ".ctl", true);
        await until("the control window to be key", async () => (await native("Control")).is_key_window === true);
        expect((await native("main")).is_key_window).toBe(false);
        await until("the main window's blur", async () => (await state<number>("M.S.blurs")) > blurs);
        await set("S.control = false");
      },
      T,
    );

    test(
      "nothing in the run was a JS error",
      async () => {
        await app.expectNoErrors();
      },
      T,
    );
  });
}
