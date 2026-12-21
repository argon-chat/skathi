import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { launch, MACOS, WINDOWS, type Bounds, type SkApp } from "../src/index";

type MenuWindow = { id: number; kind: string; owner?: number; screen: Bounds };

for (const [framework, entry] of [
  ["Vue", "main"],
  ["Svelte", "svelte"],
] as const) {
  describe(framework + " menu levels", () => {
    let app: SkApp;
    beforeAll(async () => {
      app = await launch({
        app: "packages/test/fixtures/menu-level/src/" + entry + ".ts",
        label: "menu-level-" + entry,
        window: [300, 140],
      });
    }, 120_000);
    afterAll(async () => {
      await app?.close();
    });

    async function popups(count: number) {
      const deadline = Date.now() + 5000;
      let open: MenuWindow[];
      do {
        open = ((await app.send("windows")).windows as MenuWindow[]).filter((w) => w.kind === "popup");
        if (open.length === count) return open;
        await Bun.sleep(40);
      } while (Date.now() < deadline);
      throw new Error(`Expected ${count} popup windows, found ${open.length}`);
    }
    const row = (menu: string, index: number) =>
      app.locator(`[role="menu"][aria-label="${menu}"] [role="menuitem"]`).nth(index);
    const takeEvents = () => app.eval("takeEvents()");
    const active = () =>
      app.eval('[...document.querySelectorAll("[data-keyboard]")].map(e => e.textContent.trim()).join()');

    test("a level reports its opening, its moves and why it closed", async () => {
      await app.eval('openTop(12, 40, "Notes")');
      await popups(1);
      expect(await app.eval("levelState()")).toBe("true,false");
      await app.eval('openTop(24, 60, "Draft")');
      await popups(1);
      expect(await takeEvents()).toBe("top open Notes, top reopen, top open Draft");
      await row("Playback", 0).click({ real: true });
      await popups(0);
      expect(await app.eval('document.querySelector("output").textContent')).toBe("Played Draft");
      expect(await takeEvents()).toBe("top select");
    }, 30_000);

    test("a custom trigger opens its level on hover, and a row closes only that level", async () => {
      await app.eval('openTop(12, 40, "Notes")');
      const [top] = await popups(1);
      const trigger = row("Playback", 1);
      const { x, y, w, h } = await trigger.boundingBox();
      await app.send("mouse", { window: top!.id, kind: "move", x: Math.round(x + w / 2), y: Math.round(y + h / 2) });
      const open = await popups(2);
      expect(open.find((popup) => popup.id !== top!.id)!.owner).toBe(top!.id);
      await app.locator('[aria-haspopup="menu"][aria-expanded="true"]').waitFor();
      await row("Speed", 0).click({ real: true });
      await popups(1);
      expect(await app.eval("levelState()")).toBe("true,false");
      await app.press("Escape");
      await popups(0);
      expect(await takeEvents()).toBe("top open Notes, speed open, speed close, top escape");
    }, 30_000);

    test("a submenu opened with its parent as if from the keyboard has its first row active", async () => {
      await app.eval("openTopWithSpeed()");
      const open = await popups(2);
      const nested = open.find((popup) => open.some((other) => other.id === popup.owner));
      expect(nested).toBeDefined();
      if (WINDOWS || MACOS) {
        const top = open.find((popup) => popup !== nested)!.screen;
        const { x, w } = nested!.screen;
        expect(x >= top.x + top.w - 4 || x + w <= top.x + 4).toBe(true);
      }
      expect(await active()).toBe("Speed,Done");
      await app.press("ArrowDown");
      await app.press("Enter");
      await popups(0);
      expect(await app.eval('document.querySelector("output").textContent')).toBe("Faster");
      expect(await takeEvents()).toBe("top open Keyboard, speed open, speed parent, top select");
    }, 30_000);

    test("three levels opened at once each belong to the popup before", async () => {
      await app.eval("showDetached(true)");
      try {
        await app.locator("#detached").waitFor();
        for (const [selector, kind] of [
          ["output", "main"],
          ["#detached", "popout"],
        ] as const) {
          // The main window repaints while the popups open.
          await app.eval(`openAll("${selector}"); {
            let frames = 6;
            const repaint = () => {
              document.querySelector("output").style.opacity = frames % 2 ? "0.9" : "1";
              if (--frames) requestAnimationFrame(repaint);
            };
            repaint();
          }`);
          const top = new Set<number>();
          const deadline = Date.now() + 5000;
          let chain: number[] = [];
          do {
            const all = (await app.send("windows")).windows as MenuWindow[];
            const open = all.filter((w) => w.kind === "popup");
            for (const popup of open) {
              if (all.some((w) => w.id === popup.owner && w.kind !== "popup")) top.add(popup.id);
            }
            chain = [all.find((w) => w.kind === kind)!.id];
            for (const _ of open) chain.push(open.find((popup) => popup.owner === chain.at(-1))?.id ?? 0);
          } while ((chain.length < 4 || chain.includes(0)) && Date.now() < deadline);
          expect(chain).toHaveLength(4);
          expect(chain).not.toContain(0);
          // No submenu hung from a page's window on the way.
          expect([...top]).toEqual([chain[1]!]);
          for (const left of [2, 1, 0]) {
            await app.press("Escape");
            await popups(left);
          }
        }
        await takeEvents();
      } finally {
        await app.eval("showDetached(false)");
      }
    }, 30_000);

    test("unmounting open levels closes each once and gives the keys back", async () => {
      await app.eval("openTopWithSpeed()");
      await popups(2);
      await takeEvents();
      try {
        await app.eval("showLevels(false)");
        await popups(0);
        expect(await takeEvents()).toBe("speed parent, top close");
        expect(
          await app.eval(`document.body.dispatchEvent(new KeyboardEvent("keydown", {
            key: "Escape", bubbles: true, cancelable: true
          }))`),
        ).toBe(true);
      } finally {
        await app.eval("showLevels(true)");
      }
    }, 30_000);

    test("SkSubmenu opens and closes from its ref and reports both", async () => {
      await app.eval("openMenu()");
      await popups(1);
      await app.eval("lockSubmenu(true)");
      await row("File", 1).waitFor();
      await app.eval("openSubmenu(true)");
      expect(await takeEvents()).toBe("");
      await app.eval("lockSubmenu(false)");
      await app.eval("openSubmenu(true)");
      await popups(2);
      expect(await active()).toBe("Copy,Name");
      await app.eval("openSubmenu(false); closeSubmenu()");
      await popups(1);
      await app.eval("openSubmenu(false)");
      await popups(2);
      expect(await active()).toBe("");
      await app.eval("closeMenu()");
      await popups(0);
      expect(await takeEvents()).toBe("copy open, copy close, copy open, copy parent, menu close");
    }, 30_000);
  });
}
