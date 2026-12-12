import { afterAll, describe, test } from "bun:test";
import {
  artifactPath,
  changedRegion,
  expect,
  inset,
  launch,
  parseHsla,
  readPng,
  styleValue,
  WINDOWS,
} from "../src/index";
import type { Rect } from "../src/index";

const app = await launch({ app: "shadcn", window: [1400, 900], scale: 1, label: "shadcn" });
afterAll(() => app.close());
if (WINDOWS) await app.eval('__SK_WINDOW__.appWindow.theme = "dark"');

const T = 30_000;

const ROOT = ".h-full.bg-background";
const dialog = app.locator("[role=dialog]");
const triggers = app.locator("[aria-haspopup=dialog]");

async function paintedBox(selector: string): Promise<Rect> {
  await expect(dialog).toHaveComputedStyle("opacity", "1");
  // DOM rects include transforms. Screenshots also include the window's title bar.
  const origin = await app.locator(ROOT).boundingBox();
  const box: Rect = await app.eval(`(() => {
    const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
    return { x: r.x, y: r.y, w: r.width, h: r.height };
  })()`);
  return { ...box, x: box.x + origin.x, y: box.y + origin.y };
}

async function checkConfirmPaint() {
  const core = inset(await paintedBox("[role=dialog] button.bg-primary"), 8);
  const shot = readPng(await app.screenshot(artifactPath("shadcn-dialog-confirm", "png")));
  expect(
    shot.count(core, (luma) => luma > 200),
    "the button background",
  ).toBeGreaterThan(core.w * core.h * 0.5);
  expect(
    shot.count(core, (luma) => luma < 120),
    "the Confirm label",
  ).toBeGreaterThan(30);
}

const rootBackground = async () => {
  const { computed } = await app.locator(ROOT).styles();
  return parseHsla(styleValue(computed.live ?? [], "background") ?? "");
};

describe("shadcn", () => {
  test(
    "the dialog opens in a portal, shows Confirm and closes on Escape",
    async () => {
      await expect(dialog).toHaveCount(0);
      await triggers.first().click();
      try {
        await expect(dialog).toBeVisible();
        await expect(app.locator("[role=dialog] h2")).toHaveText("Portalled content");
        await expect(app.locator("[role=dialog] button.bg-primary")).toHaveText("Confirm");
        const box = await dialog.boundingBox();
        const root = await app.locator(ROOT).boundingBox();
        expect(box.w).toBeGreaterThan(root.w / 4);
        if (WINDOWS) await checkConfirmPaint();
      } finally {
        await app.press("Escape");
        await expect(dialog).toHaveCount(0);
      }
    },
    T,
  );

  test(
    "the checkbox toggles its data-state",
    async () => {
      // reka's CheckboxRoot keeps its state in the attribute the Tailwind variant reads
      // (`data-[state=checked]:bg-primary`), so the attribute IS the component's public state.
      await expect(app.locator("#terms[data-state=checked]")).toHaveCount(1);
      await expect(app.locator("label[for=terms]")).toHaveText("Accept terms (true)");

      await app.locator("#terms").click();

      await expect(app.locator("#terms[data-state=checked]")).toHaveCount(0);
      await expect(app.locator("#terms[data-state=unchecked]")).toHaveCount(1);
      await expect(app.locator("label[for=terms]")).toHaveText("Accept terms (false)");

      await app.locator("#terms").click();
      await expect(app.locator("#terms[data-state=checked]")).toHaveCount(1);
    },
    T,
  );

  test(
    "the dark-mode class flips the computed background",
    async () => {
      // Nothing below the root knows a theme exists, so the root's own resolved background is the
      // honest place to read the flip.
      const toggle = app.locator("#theme-toggle");
      await expect(toggle).toHaveText("theme: system");

      await toggle.click();
      await expect(toggle).toHaveText("theme: light");
      await expect(app.locator(ROOT)).toHaveEngineStyle("background", "l: 1.0");
      await expect(app.locator(".dark")).toHaveCount(0);
      const light = await rootBackground();
      expect(light!.l).toBe(1);

      await toggle.click();
      await expect(toggle).toHaveText("theme: dark");
      await expect(app.locator(".dark")).toHaveCount(1);
      const dark = await rootBackground();
      expect(dark!.l).toBeLessThan(0.1);

      // …and a token two levels down re-resolved with it, which is the part a root-only assertion
      // would miss.
      await expect(app.locator(".text-card-foreground").first()).toHaveEngineStyle("color", /l: 0\.9[0-9]*/);

      // Back to where the file found it, so the tests stay order-independent.
      await toggle.click();
      await expect(toggle).toHaveText("theme: system");
    },
    T,
  );

  test(
    "the popover shows its body over the page and closes on Escape",
    async () => {
      const popover = app.locator("[role=dialog][data-side]");
      const before = WINDOWS ? readPng(await app.screenshot(artifactPath("shadcn-popover-before", "png"))) : null;
      await triggers.nth(1).click();
      try {
        await expect(popover).toBeVisible();
        await expect(popover).toHaveText("Popover body");
        if (!before) return;

        const panel = await paintedBox(popover.selector);
        const after = readPng(await app.screenshot(artifactPath("shadcn-popover-after", "png")));
        const changed = changedRegion(after, before, 24, panel);
        expect(changed?.w ?? 0, "the popover did not paint its panel").toBeGreaterThan(100);

        const core = inset(panel, 10);
        let fresh = 0;
        let survived = 0;
        for (let y = Math.round(core.y); y < core.y + core.h; y++) {
          for (let x = Math.round(core.x); x < core.x + core.w; x++) {
            if (after.luma(x, y) <= 150) continue;
            if (before.luma(x, y) > 150) survived++;
            else fresh++;
          }
        }
        expect(fresh, "the popover's body text was never painted").toBeGreaterThan(50);
        expect(survived, "the page painted through an opaque panel").toBeLessThan(fresh / 4);
      } finally {
        await app.press("Escape");
        await expect(popover).toHaveCount(0);
      }
    },
    T,
  );

  test(
    "the select viewport is as tall as its items, not as its trigger",
    async () => {
      await app.locator("[role=combobox]").first().click();
      await expect(app.locator("[role=option]")).toHaveCount(2);

      const viewport = await app.locator("[data-reka-select-viewport]").boundingBox();
      const items = await app.locator("[role=option]").all();
      expect(items.length).toBe(2);
      for (const item of items) {
        expect(item.bounds!.y).toBeGreaterThanOrEqual(viewport.y - 1);
        expect(item.bounds!.y + item.bounds!.h).toBeLessThanOrEqual(viewport.y + viewport.h + 1);
      }
      const trigger = await app.locator("[role=combobox]").first().boundingBox();
      expect(viewport.h).toBeGreaterThan(trigger.h * 2);

      await app.press("Escape");
      await expect(app.locator("[role=option]")).toHaveCount(0);
    },
    T,
  );

  test(
    "the app logged nothing broken",
    async () => {
      // Advisories are NOT errors here on purpose: this app is the compat trial, and the advisory
      // stream is the deliverable rather than the defect.
      await app.expectNoErrors();
    },
    T,
  );
});
