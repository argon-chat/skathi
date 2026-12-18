import { expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { compileAppEffects, writeEffectFiles } from "../../cli/effects/compile";
import { resolveCompiler } from "../../cli/effects/redslangc";
import { launch, readPng, SCREENSHOTS, type SkApp } from "../src/index";

const fixture = join(import.meta.dir, "../fixtures/final-color");

test.skipIf(!SCREENSHOTS)(
  "finalColor keeps each window's parameters across shader reloads",
  async () => {
    const { path } = await resolveCompiler();
    const work = mkdtempSync(join(tmpdir(), "sk-final-color-"));
    let host: SkApp | undefined;
    try {
      const on = join(work, "on");
      const off = join(work, "off");
      writeEffectFiles(on, (await compileAppEffects(fixture, path)).files);
      mkdirSync(join(work, "shaders"));
      writeEffectFiles(off, (await compileAppEffects(work, path)).files);
      const app = await launch({
        app: "packages/test/fixtures/final-color/src/main.ts",
        window: [360, 280],
        label: "final-color",
        env: { SK_EFFECTS_DIR: on },
      });
      host = app;
      const opened = Date.now() + 5000;
      let id = Number(await app.eval("popoutId()"));
      while (!id && Date.now() < opened) {
        await Bun.sleep(50);
        id = Number(await app.eval("popoutId()"));
      }
      expect(id).toBeGreaterThan(0);
      const frame = async (rgb: number[], window?: number) => {
        const deadline = Date.now() + 5000;
        let actual: number[];
        do {
          const shot = await app.send("screenshot", {
            ...(window && { window }),
            path: join(work, "frame.png"),
            backend: "render_to_image",
          });
          const image = readPng(shot.path);
          actual = image.at(image.width >> 1, image.height >> 1);
          if (actual.every((channel, i) => Math.abs(channel - rgb[i]!) <= 1)) break;
          await Bun.sleep(80);
        } while (Date.now() < deadline);
        for (const [i, channel] of actual.entries()) expect(Math.abs(channel - rgb[i]!)).toBeLessThanOrEqual(1);
      };
      const red = [255, 0, 0],
        blue = [0, 0, 255],
        black = [0, 0, 0],
        white = [255, 255, 255];
      await frame(black);
      await app.eval("grade(0); 0");
      await frame(blue);
      await frame(black, id);
      await app.eval(`grade(0, ${id}); 0`);
      await frame(red, id);
      await app.eval("grade(1); 0");
      await frame(white);
      await frame(red, id);
      const reload = (dir: string) => writeFileSync(join(app.slotDir, "effects-changed.json"), JSON.stringify({ dir }));
      reload(off);
      await frame(red);
      await frame(blue, id);
      reload(on);
      await frame(white);
      await frame(red, id);
    } finally {
      await host?.close();
      rmSync(work, { recursive: true, force: true });
    }
  },
  60_000,
);
