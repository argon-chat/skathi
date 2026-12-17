import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { readFileSync, statSync } from "node:fs";
import { dlopen, FFIType, ptr } from "bun:ffi";
import { artifactPath, launch, MACOS, readPng, SCREENSHOTS, WINDOWS, type Bounds, type SkApp } from "../src/index";

type MenuWindow = { id: number; kind: string; owner?: number; screen: Bounds };
async function windows(app: SkApp) {
  return (await app.send("windows")).windows as MenuWindow[];
}
async function popups(app: SkApp, count: number) {
  const deadline = Date.now() + 5000;
  let open: MenuWindow[];
  do {
    open = (await windows(app)).filter((w) => w.kind === "popup");
    if (open.length === count) return open;
    await Bun.sleep(40);
  } while (Date.now() < deadline);
  throw new Error(
    `Expected ${count} popup windows, found ${open.length}. ${JSON.stringify((await app.logs()).entries.slice(-6))}`,
  );
}
for (const [framework, entry] of [
  ["Vue", "main"],
  ["Svelte", "svelte"],
] as const) {
  describe(framework + " native context menu", () => {
    let app: SkApp;
    beforeAll(async () => {
      app = await launch({
        app: "packages/test/fixtures/context-menu/src/" + entry + ".ts",
        label: "context-menu-" + entry,
        env: { SK_PROBE_REVEAL: "1", SK_LOG: "gpui_platform_apple=info" },
        window: [300, 140],
      });
      if (WINDOWS) {
        // A newly shown popup under the system pointer gets a WM_MOUSEMOVE after the test move.
        const user32 = dlopen("user32.dll", {
          GetCursorPos: { args: [FFIType.ptr], returns: FFIType.i32 },
          GetWindowRect: { args: [FFIType.u64, FFIType.ptr], returns: FFIType.i32 },
        });
        try {
          const point = new Int32Array(2),
            rect = new Int32Array(4);
          if (!user32.symbols.GetCursorPos(ptr(point)) || !user32.symbols.GetWindowRect(await app.hwnd(), ptr(rect))) {
            throw new Error("Cannot locate the pointer and the menu fixture");
          }
          const side = point[0]! < (rect[0]! + rect[2]!) / 2 ? 0.85 : 0.15;
          await app.eval(`moveTo(screen.availLeft + Math.round((screen.availWidth - outerWidth) * ${side}), screenY)`);
        } finally {
          user32.close();
        }
      }
    }, 120_000);
    afterAll(async () => {
      await app?.close();
    });

    test.if(WINDOWS)(
      "each popup stays above its owner in the owner's z-order band",
      async () => {
        const user32 = dlopen("user32.dll", {
          GetWindow: { args: [FFIType.u64, FFIType.u32], returns: FFIType.u64 },
          GetWindowLongPtrW: { args: [FFIType.u64, FFIType.i32], returns: FFIType.i64 },
        });
        const { GetWindow, GetWindowLongPtrW } = user32.symbols;
        const topmost = (hwnd: bigint) => (Number(GetWindowLongPtrW(hwnd, -20)) & 8) !== 0;
        const ownedAbove = (owner: bigint) => {
          for (let hwnd = BigInt(GetWindow(owner, 3)); hwnd; hwnd = BigInt(GetWindow(hwnd, 3))) {
            if (BigInt(GetWindow(hwnd, 4)) === owner) return hwnd;
          }
          throw new Error("No owned popup above " + owner);
        };
        try {
          const owner = await app.hwnd();
          for (const pinned of [true, false]) {
            await app.eval(`__SK_WINDOW__.appWindow.alwaysOnTop = ${pinned}`);
            const deadline = Date.now() + 3000;
            while (topmost(owner) !== pinned && Date.now() < deadline) await Bun.sleep(20);
            expect(topmost(owner)).toBe(pinned);
            await app.locator("button").first().click({ real: true });
            await popups(app, 1);
            const menu = ownedAbove(owner);
            expect(topmost(menu)).toBe(pinned);
            await app.press("Home");
            await app.press("ArrowDown");
            await app.press("ArrowRight");
            await popups(app, 2);
            expect(topmost(ownedAbove(menu))).toBe(pinned);
            await app.eval("closeMenu()");
            await popups(app, 0);
          }
        } finally {
          user32.close();
          await app.eval("closeMenu(); __SK_WINDOW__.appWindow.alwaysOnTop = false");
        }
      },
      30_000,
    );

    test("a mounted keymap relabels its physical key and handles the same position", async () => {
      expect(await app.eval("__sk_keyScans.KeyQ")).toBe(0x10);
      await app.eval("globalThis.savedKeyLegends = __sk_keyLegends");
      const send = (code: string, selector = "button") =>
        app.eval(`{ const target = document.querySelector(${JSON.stringify(selector)});
        for (const type of ["keydown", "keyup"]) target.dispatchEvent(new KeyboardEvent(type, {
          bubbles: true, cancelable: true, key: "й", code: ${JSON.stringify(code)}, ctrlKey: true
        })); }`);
      try {
        await app.eval('__sk_keyLegends = {KeyQ: "й"}; __sk_keyLayoutChanged()');
        await app.locator('#layout-shortcut[aria-label="Control plus Й"][data-scope="app"]').waitFor();
        await send("KeyF");
        expect(await app.eval('document.querySelector("output").textContent')).not.toBe("Shortcut fired");
        await app.eval("showDetached(true)");
        await app.locator("#detached-trigger").waitFor();
        await send("KeyQ", "#detached-trigger");
        expect(await app.eval('document.querySelector("output").textContent')).toBe("Shortcut fired");
        await app.eval('__sk_keyLegends = {KeyQ: "a"}; __sk_keyLayoutChanged()');
        await app.locator('#layout-shortcut[aria-label="Control plus A"]').waitFor();
      } finally {
        await app.eval("showDetached(false); __sk_keyLegends = savedKeyLegends; __sk_keyLayoutChanged()");
      }
    });

    test("closing a focused SkWindow releases the shared document focus", async () => {
      await app.eval("showDetached(true)");
      try {
        await app.locator("#detached-trigger").waitFor();
        await app.eval('document.querySelector("#detached-trigger").focus()');
        const deadline = Date.now() + 3000;
        while (!(await app.eval('document.activeElement?.id === "detached-trigger"'))) {
          if (Date.now() >= deadline) throw new Error("The detached button did not receive focus");
          await Bun.sleep(20);
        }
      } finally {
        await app.eval("showDetached(false)");
      }
      expect(await app.eval('document.querySelector("#detached-trigger") === null')).toBe(true);
      expect(await app.eval("document.activeElement === document.body")).toBe(true);
    });

    test("closing a detached window balances its held shortcut", async () => {
      await app.eval("showDetached(true)");
      try {
        await app.locator("#detached-trigger").waitFor();
        await app.eval(`document.querySelector("#detached-trigger").dispatchEvent(new KeyboardEvent("keydown", {
          bubbles: true, key: "k", code: "KeyQ", ctrlKey: true
        }))`);
        expect(await app.eval('document.querySelector("output").textContent')).toBe("Shortcut fired");
      } finally {
        await app.eval("showDetached(false)");
      }
      expect(await app.eval('document.querySelector("output").textContent')).toBe("Shortcut cancelled");
    });

    test("opens a saved point and routes the custom row's arrows to its native slider", async () => {
      try {
        await app.eval("setMenuControls(true); openMenuAt(18, 30)");
        const [menu] = await popups(app, 1);
        const main = (await windows(app)).find((w) => w.kind === "main")!;
        if (WINDOWS) {
          expect(Math.abs(menu!.screen.x - main.screen.x - 18)).toBeLessThanOrEqual(2);
          expect(Math.abs(menu!.screen.y - main.screen.y - 30)).toBeLessThanOrEqual(2);
        }
        await app.press("Home");
        await app.press("ArrowDown");
        await app.locator("#speed-row[data-active]").waitFor();
        await app.eval(`document.querySelector("#menu-speed").addEventListener("change", e => {
          e.target.dataset.changed = e.target.value;
        })`);
        await app.press("ArrowRight");
        await app.locator('#menu-speed[data-changed="3"]').waitFor();
        await app.eval(`document.querySelector("#speed-row").addEventListener("menukeydown", e => {
          e.preventDefault();
        }, {once: true})`);
        await app.press("ArrowRight");
        await app.press("ArrowLeft");
        await app.locator('#menu-speed[data-changed="2"]').waitFor();
      } finally {
        await app.eval("closeMenu(); setMenuControls(false)");
        await popups(app, 0);
      }
    }, 30_000);

    test("updates the material of two open levels without replacing either native window", async () => {
      await app.eval(`globalThis.savedMenuStyle = __sk_context_menu_style;
        globalThis.menuMaterials = [];
        globalThis.__sk_context_menu_style = (id, material, corner, shadow) => {
          menuMaterials.push(material);
          return savedMenuStyle(id, material, corner, shadow);
        }`);
      try {
        await app.locator("button").first().click({ real: true });
        await popups(app, 1);
        await app.press("Home");
        await app.press("ArrowDown");
        await app.press("ArrowRight");
        const before = (await popups(app, 2)).map((w) => w.id);
        await app.eval('setMenuBackdrop("transparent")');
        expect(await app.eval("menuMaterials.slice(-2).join()")).toBe("transparent,transparent");
        expect((await popups(app, 2)).map((w) => w.id)).toEqual(before);
        await app.eval('setMenuBackdrop("acrylic")');
        expect(await app.eval("menuMaterials.slice(-2).join()")).toBe("acrylic,acrylic");
      } finally {
        await app.eval('closeMenu(); setMenuBackdrop("acrylic"); globalThis.__sk_context_menu_style = savedMenuStyle');
        await popups(app, 0);
      }
    }, 30_000);

    test.if(WINDOWS)(
      "prefers above an element even when below also fits",
      async () => {
        await app.eval(`globalThis.savedMenuBounds = __SK_WINDOW__.appWindow.getBounds();
        moveTo(screen.availLeft + 48, screen.availTop + Math.round(screen.availHeight / 2))`);
        try {
          const button = app.locator("button").first();
          const height = (await button.boundingBox()).h;
          await button.click({ real: true });
          const [below] = await popups(app, 1);
          await app.eval('closeMenu(); setMenuPlacement("above")');
          await popups(app, 0);
          await button.click({ real: true });
          const [above] = await popups(app, 1);
          const gap = below!.screen.y - above!.screen.y - above!.screen.h;
          expect(Math.abs(gap - height)).toBeLessThanOrEqual(2);
        } finally {
          await app.eval('closeMenu(); setMenuPlacement("below"); __SK_WINDOW__.appWindow.setBounds(savedMenuBounds)');
          await popups(app, 0);
        }
      },
      30_000,
    );

    test("opens at the pointer, handles disabled items, and selects from a native submenu", async () => {
      await app.eval('__SK_WINDOW__.appWindow.theme = "light"');
      const button = app.locator("button").nth(1);
      const bounds = await button.boundingBox();
      const x = Math.round(bounds.x + 4),
        y = Math.round(bounds.y + bounds.h - 3);
      const logStart = MACOS ? statSync(app.hostLog).size : 0;
      await app.send("mouse", { x, y, kind: "click", button: 2 });
      const [popup] = await popups(app, 1);
      if (MACOS) {
        const deadline = Date.now() + 5000;
        for (;;) {
          const { windows } = await app.send("windows", { native: true });
          const panel = windows.find((w: MenuWindow) => w.id === popup!.id)?.native;
          if (panel?.is_visible && panel.alpha === 1 && panel.ignores_mouse_events === false) {
            const lines = readFileSync(app.hostLog).subarray(logStart).toString("utf8").split("\n");
            const armed = lines.filter((l) => l.includes("popup timeout armed")).length;
            const resumed = lines.filter((l) => l.includes("Metal command queue resumed")).length;
            console.info("Metal popup recovery", framework, {
              armed,
              resumed,
              alpha: panel.alpha,
              ignoresMouse: panel.ignores_mouse_events,
            });
            expect(armed).toBeGreaterThan(0);
            expect(resumed).toBeGreaterThan(0);
            break;
          }
          if (Date.now() > deadline) throw new Error("menu did not reveal: " + JSON.stringify(panel));
        }
      }
      const shortcut = app.locator('[role="menuitem"] kbd[aria-label="F2"]');
      expect(await shortcut.count()).toBe(1);
      expect((await shortcut.boundingBox()).w).toBeGreaterThan(8);
      const main = (await windows(app)).find((w) => w.kind === "main")!;
      expect(popup!.screen.w).toBeGreaterThan(150);
      expect(popup!.screen.h).toBeGreaterThan(96);
      if (WINDOWS) {
        expect(Math.abs(popup!.screen.x - main.screen.x - x)).toBeLessThanOrEqual(2);
        expect(Math.abs(popup!.screen.y - main.screen.y - y)).toBeLessThanOrEqual(2);
        expect(popup!.screen.y + popup!.screen.h).toBeGreaterThan(main.screen.y + main.screen.h);
      }
      // A newly mapped native popup can already have a row under the desktop pointer.
      await app.press("Home");
      expect(await app.eval('document.querySelector("[data-active]").textContent')).toBe("Open");
      if (SCREENSHOTS) {
        const light = artifactPath("context-menu-light-" + entry, "png");
        const dark = artifactPath("context-menu-dark-" + entry, "png");
        await app.send("screenshot", { window: popup!.id, path: light });
        await app.eval('__SK_WINDOW__.appWindow.theme = "dark"');
        const sample = (path: string) => readPng(path).at(80, 50)[0];
        const deadline = Date.now() + 4000;
        do {
          await Bun.sleep(50);
          await app.send("screenshot", { window: popup!.id, path: dark });
        } while (sample(light) - sample(dark) < 60 && Date.now() < deadline);
        expect(sample(light) - sample(dark)).toBeGreaterThanOrEqual(60);
      }
      await app.press("ArrowDown");
      await app.press("ArrowRight");
      expect(await popups(app, 2)).toHaveLength(2);
      await app.press("Escape");
      expect(await popups(app, 1)).toHaveLength(1);
      await app.press("ArrowRight");
      const nested = (await popups(app, 2)).find((p) => p.id !== popup!.id)!;
      expect(nested.owner).toBe(popup!.id);
      const item = await app.locator('[role="menu"][aria-label="Copy"] [role="menuitem"]').first().boundingBox();
      await app.send("mouse", {
        window: nested.id,
        x: item.x + item.w / 2,
        y: item.y + item.h / 2,
        kind: "click",
        button: 0,
      });
      await popups(app, 0);
      expect(await app.eval('document.querySelector("output").textContent')).toBe("Copied Draft.txt");
    }, 30_000);

    test("opens a submenu on hover and ignores a disabled action", async () => {
      await app.locator("button").first().click({ real: true });
      const [menu] = await popups(app, 1);
      await app.send("mouse", { window: menu!.id, x: 32, y: 50, kind: "click" });
      await popups(app, 1);
      const copy = await app.locator('[aria-haspopup="menu"]').first().boundingBox();
      await app.send("mouse", { window: menu!.id, x: 32, y: copy.y + copy.h / 2, kind: "move" });
      const nested = (await popups(app, 2)).find((p) => p.owner === menu!.id);
      expect(nested).toBeDefined();
      await app.locator('[role="menu"][aria-label="Copy"] [role="menuitem"]').first().click({ real: true });
      await popups(app, 0);
      expect(await app.eval('document.querySelector("output").textContent')).toBe("Copied Notes.txt");
    }, 30_000);

    test("keeps a submenu open across a diagonal and switches when the pointer turns away", async () => {
      for (const flip of WINDOWS ? [false, true] : [false]) {
        try {
          if (WINDOWS) {
            await app.eval(`document.querySelector("button").dispatchEvent(new MouseEvent("contextmenu", {
              bubbles: true, button: 2, clientX: screen.availLeft - screenX + ${flip ? "screen.availWidth - 12" : "24"},
              clientY: screen.availTop - screenY + ${flip ? "screen.availHeight - 3" : "40"}
            }))`);
          } else await app.locator("button").first().click({ real: true });
          const [parent] = await popups(app, 1);
          // Each leg must reach the menu. The host coalesces mouse moves within a frame.
          await app.eval(`{
            const menu = document.querySelector('[aria-label="File actions"]');
            menu.addEventListener("mousemove", e => {
              menu.dataset.pointerAt = Math.round(e.clientX) + "," + Math.round(e.clientY);
            });
          }`);
          const move = async (x: number, y: number) => {
            x = Math.round(x);
            y = Math.round(y);
            await app.send("mouse", { window: parent!.id, kind: "move", x, y });
            await app.locator(`[data-pointer-at="${x},${y}"]`).waitFor();
          };
          const triggers = app.locator('[aria-haspopup="menu"]');
          const copy = await triggers.first().boundingBox();
          const sibling = await triggers.nth(1).boundingBox();
          const startX = copy.x + copy.w / 2;
          const startY = copy.y + copy.h * 0.7;
          const siblingY = sibling.y + sibling.h / 2;
          await move(startX, startY);
          await app.locator('[role="menu"][aria-label="Copy"] [role="menuitem"]').first().waitFor();
          const child = (await popups(app, 2)).find((p) => p.owner === parent!.id)!;
          const left = child.screen.x < parent!.screen.x;
          if (WINDOWS) expect(left).toBe(flip);
          if (flip) expect(child.screen.y).toBeLessThan(parent!.screen.y + copy.y);
          const direction = left ? -1 : 1;
          const nearX = startX + direction * copy.w * 0.18;
          const acrossX = startX + (direction * copy.w) / 3;
          await move(nearX, copy.y + copy.h - 1);
          await move(nearX, sibling.y + 1);
          await move(acrossX, siblingY);
          await move(acrossX - direction, siblingY + 1);
          await move(acrossX - 2 * direction, siblingY);
          await Bun.sleep(250);
          expect(await app.locator('[aria-haspopup="menu"][aria-expanded="true"][data-active]').textContent()).toBe(
            "Copy",
          );
          await app.send("mouse", { window: child.id, kind: "move", x: child.screen.w / 2, y: 18 });
          await app.locator('[aria-label="Copy"] [data-active]').waitFor();

          await move(startX, startY);
          await move(acrossX, siblingY);
          if (flip) {
            await app.send("mouse", { window: parent!.id, x: acrossX, y: siblingY, kind: "click" });
          } else {
            for (const retreat of [2, 4, 8]) await move(acrossX - direction * retreat, siblingY);
          }
          await app.locator('[role="menu"][aria-label="Move"]').waitFor();
          expect(await app.locator('[aria-haspopup="menu"][aria-expanded="true"][data-active]').textContent()).toBe(
            "Move",
          );
          if (MACOS) {
            const replacement = (await popups(app, 2)).find((p) => p.owner === parent!.id)!;
            // The replaced submenu keeps its panel on screen until the sibling has drawn in another.
            expect(replacement.id).not.toBe(child.id);
            expect(replacement.screen.h).toBeLessThan(child.screen.h);
            await app.locator('[aria-label="Move"] [role="menuitem"]').first().click({ real: true });
            expect(await app.locator("output").textContent()).toBe("Archived Notes.txt");
          }
        } finally {
          await app.eval("closeMenu()");
          await popups(app, 0);
        }
      }
    }, 30_000);

    test("resizes for reactive content and belongs to the window containing the anchor", async () => {
      try {
        await app.eval("setExtraMenuItem(false); showDetached(true)");
        await app.locator("#detached-trigger").click({ real: true });
        const owner = (await windows(app)).find((win) => win.kind === "popout");
        expect(owner).toBeDefined();
        const [menu] = await popups(app, 1);
        expect(menu!.owner).toBe(owner!.id);
        const initial = menu!.screen;
        const waitForSize = async (matches: (bounds: Bounds) => boolean) => {
          const deadline = Date.now() + 3000;
          let bounds: Bounds;
          do {
            const [current] = await popups(app, 1);
            bounds = current!.screen;
            if (matches(bounds)) return bounds;
            await Bun.sleep(40);
          } while (Date.now() < deadline);
          return bounds;
        };
        await app.eval("setExtraMenuItem(true)");
        const prompt = app.locator('kbd[aria-label="Middle mouse button, or Cross button"]');
        await prompt.waitFor();
        const expanded = await waitForSize(({ w, h }) => w > initial.w && h > initial.h);
        expect(expanded.w).toBeGreaterThan(initial.w);
        expect(expanded.h).toBeGreaterThan(initial.h);
        expect(await app.locator('.sk-kbd-key[data-device="mouse"] svg').count()).toBe(1);
        expect(await app.locator('.sk-kbd-key[data-shape="face"] svg').count()).toBe(1);
        await app.eval("setExtraMenuItem(false)");
        const restored = await waitForSize(({ w, h }) => w === initial.w && h === initial.h);
        expect([restored.w, restored.h]).toEqual([initial.w, initial.h]);
        await app.eval("showDetached(false)");
        await popups(app, 0);
        expect(await app.eval('document.querySelector("[role=menu]") === null')).toBe(true);
      } finally {
        await app.eval("closeMenu(); showDetached(false); setExtraMenuItem(false)");
        await popups(app, 0);
      }
    }, 30_000);

    test.skipIf(!SCREENSHOTS)(
      "draws the tested safe zone and leaves the missed sample on the parent",
      async () => {
        for (const debug of [false, true]) {
          await app.eval(`showMenuAim(${debug})`);
          try {
            await app.locator("button").first().click({ real: true });
            const [parent] = await popups(app, 1);
            const copy = await app.locator('[aria-haspopup="menu"]').first().boundingBox();
            const next = await app.locator('[aria-haspopup="menu"]').nth(1).boundingBox();
            const first = await app.locator('[role="menuitem"]').first().boundingBox();
            const move = (x: number, y: number) =>
              app.send("mouse", { window: parent!.id, kind: "move", x: Math.round(x), y: Math.round(y) });
            const sample = async (label: string, rgb: number[], at?: { x: number; y: number }) => {
              const path = artifactPath(`context-menu-aim-${entry}-${debug}-${label}`, "png");
              const deadline = Date.now() + 3000;
              do {
                await app.send("screenshot", { window: parent!.id, path });
                const img = readPng(path);
                const sx = img.width / parent!.screen.w,
                  sy = img.height / parent!.screen.h;
                const rect = at
                  ? { x: (at.x - 6) * sx, y: (at.y - 6) * sy, w: 12 * sx, h: 12 * sy }
                  : { x: 0, y: 0, w: img.width, h: img.height };
                const count = img.count(rect, (_, pixel) => pixel.every((v, i) => Math.abs(v - rgb[i]!) < 20));
                if (!debug || label === "tracking" || count >= 5) return count;
                await Bun.sleep(40);
              } while (Date.now() < deadline);
              return 0;
            };
            const startX = copy.x + copy.w / 2;
            await move(startX, copy.y + copy.h * 0.7);
            const child = (await popups(app, 2)).find((w) => w.owner === parent!.id)!;
            // An idle parent must paint the zone before another input or screenshot wakes its window.
            await Bun.sleep(250);
            expect((await sample("tracking", [0, 122, 174])) >= 5).toBe(debug);
            const dir = child.screen.x < parent!.screen.x ? -1 : 1;
            await move(startX + (dir * copy.w) / 3, next.y + 3);
            expect((await sample("held", [0, 131, 106])) >= 5).toBe(debug);
            await app.locator('[aria-label="Copy"][role="menu"]').waitFor();
            const miss = { x: Math.round(startX), y: Math.round(first.y + first.h / 2) };
            await move(miss.x, miss.y);
            await popups(app, 1);
            await move(first.x + 12, miss.y);
            expect((await sample("released", [212, 65, 51], miss)) >= 5).toBe(debug);
            await app.send("mouse", { window: parent!.id, kind: "click", ...miss });
            await popups(app, 0);
            expect(await app.eval('document.querySelector("output").textContent')).toBe("Opened Notes.txt");
          } finally {
            await app.eval("closeMenu(); showMenuAim(false)");
            await popups(app, 0);
          }
        }
      },
      30_000,
    );

    test.skipIf(!MACOS)(
      "minimizes the owner with a native menu and submenu open",
      async () => {
        const waitForMinimized = async (want: boolean) => {
          const deadline = Date.now() + 5000;
          let minimized = await app.eval("__SK_WINDOW__.appWindow.isMinimized()");
          while (minimized !== want && Date.now() < deadline) {
            await Bun.sleep(50);
            minimized = await app.eval("__SK_WINDOW__.appWindow.isMinimized()");
          }
          expect(minimized).toBe(want);
        };
        try {
          await app.locator("button").first().click({ real: true });
          const [menu] = await popups(app, 1);
          await app.locator('[aria-haspopup="menu"]').first().click({ real: true });
          expect((await popups(app, 2)).some((child) => child.owner === menu!.id)).toBe(true);
          await app.eval('setTimeout(() => __SK_WINDOW__.appWindow.minimize(), 50); "ok"');
          await popups(app, 0);
          await waitForMinimized(true);
        } finally {
          await app.eval('closeMenu(); __SK_WINDOW__.appWindow.restore(); "ok"');
          await waitForMinimized(false);
          await popups(app, 0);
        }
      },
      30_000,
    );

    test("scrolling a native menu row into view leaves its owner in place", async () => {
      const ownerPosition = () =>
        app.eval('[document.body.scrollTop, document.querySelector("button").getBoundingClientRect().y]');
      try {
        await app.eval('document.querySelector("main").style.minHeight = "600px"');
        await app.locator("button").first().click({ real: true });
        await popups(app, 1);
        const row = app.locator('[aria-haspopup="menu"]').nth(1);
        await row.boundingBox();
        expect(await app.eval("document.body.scrollHeight > document.body.clientHeight")).toBe(true);
        const before = await ownerPosition();
        await app.press("End");
        expect(await app.eval('document.querySelector("[data-keyboard]")?.textContent')).toBe("Move");
        await app.eval('document.querySelector("[data-keyboard]").scrollIntoView({block: "start"})');
        expect(await ownerPosition()).toEqual(before);
      } finally {
        await app.eval(
          'closeMenu(); document.querySelector("main").style.removeProperty("min-height"); document.body.scrollTop = 0',
        );
        await popups(app, 0);
      }
    }, 30_000);

    test("opens at the focused element, retains focus, and dismisses on an outside press", async () => {
      expect(
        await app.eval(
          'const trigger = document.querySelector("button"); trigger.focus(); document.activeElement === trigger',
        ),
      ).toBe(true);
      await app.press("Shift+F10");
      const [opened] = await popups(app, 1);
      // A reopened native window reports its first pointer position even when the mouse hasn't moved.
      await app.eval(`{ const disabled = document.querySelector('[role="menuitem"][aria-disabled="true"]');
        for (const type of ["mouseover", "mousemove"]) {
          disabled.dispatchEvent(new MouseEvent(type, { bubbles: true, clientX: 13, clientY: 43, movementX: 0, movementY: 0 }));
        } }`);
      expect(await app.eval('document.querySelector("[data-active]")?.textContent')).toBe("Open");
      await app.press("End");
      expect(await app.eval('document.querySelector("[data-keyboard]")?.textContent')).toBe("Move");
      const first = await app.locator('[role="menuitem"]').first().boundingBox();
      // Address the current native surface after layout. Wayland can remap an xdg_popup.
      const [menu] = await popups(app, 1);
      expect(menu!.owner).toBe(opened!.owner);
      const pointer = await app.send("pick", { window: menu!.id });
      const x = first.x + first.w * (Number(pointer.x) < first.x + first.w / 2 ? 0.75 : 0.25);
      await app.send("mouse", { window: menu!.id, kind: "move", x, y: first.y + first.h / 2 });
      await app.locator('[role="menuitem"][data-active]:not([data-keyboard])').waitFor();
      expect(await app.eval('document.querySelector("[data-active]")?.textContent')).toBe("Open");
      await app.press("Enter");
      await popups(app, 0);
      expect(await app.eval('document.querySelector("output").textContent')).toBe("Opened Notes.txt");
      expect(await app.eval('document.activeElement === document.querySelector("button")')).toBe(true);
      await app.locator("button").nth(1).click({ real: true });
      await popups(app, 1);
      await app.send("mouse", { x: 285, y: 18, kind: "click" });
      await popups(app, 0);
      await app.locator("button").first().click({ real: true });
      await popups(app, 1);
      await app.eval("closeMenu()");
      await popups(app, 0);
    }, 30_000);
  });
}
