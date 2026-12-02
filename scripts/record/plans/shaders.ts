// The clips of the shader library guide: apps/elements/shaders compiled into a scratch folder the
// host reads through SK_EFFECTS_DIR, each scene cropped to its own box. The loop window is 6 s.
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { compileAppEffects, writeEffectFiles } from "../../../packages/cli/effects/compile";
import { resolveCompiler } from "../../../packages/cli/effects/redslangc";
import { REPO, WORK_DIR } from "../../../packages/test/src/index";
import { Driver, until } from "../driver";
import type { AppPlans, Clip } from "../record";
import { sleep } from "../win32";

const LOOP = 6000;
const CROP = "[data-demo-crop]";

const scene = (poster: number): Clip => ({
  poster,
  crop: CROP,
  async plan() {
    const start = Date.now();
    await until(start, LOOP + 300);
    return { start, end: start + LOOP };
  },
});

export const plans: AppPlans = {
  app: "elements",
  group: "shaders",
  window: [1280, 800],
  async prepare() {
    const compiler = await resolveCompiler();
    const { files } = await compileAppEffects(join(REPO, "apps/elements"), compiler.path);
    mkdirSync(WORK_DIR, { recursive: true });
    const dir = mkdtempSync(join(WORK_DIR, "record-shaders-"));
    writeEffectFiles(dir, files);
    return {
      app: "elements",
      env: { SK_EFFECTS_DIR: dir },
      dispose: () => rmSync(dir, { recursive: true, force: true }),
    };
  },
  clips: {
    "tinted-glass": scene(0.25),
    aurora: scene(0.1),
    "contrast-check": scene(0.25),
    "overlay-tint": scene(0.25),
    "sdf-badge": scene(0.25),
    "click-ripple": {
      poster: 0.3,
      crop: CROP,
      async plan(d: Driver) {
        const at = (i: number, dx: number, dy: number) => d.center(`[data-demo=tile-${i}]`, dx, dy);
        const targets = [await at(0, -40, -20), await at(2, 50, 10), await at(1, 10, -30)];
        const rest = await at(1, 0, 110);
        const tap = async () => {
          await d.mouse("down", d.pos);
          await sleep(90);
          await d.mouse("up", d.pos);
        };
        const start = Date.now();
        await until(start, 400);
        await d.show(rest);
        for (const p of targets) {
          await d.move(p, 600);
          await tap();
          await sleep(700);
        }
        await d.move(rest, 600);
        await d.hide();
        await until(start, LOOP);
        return { start, end: start + LOOP };
      },
    },
    "film-grain": { ...scene(0.5), fine: true },
    "frosted-panel": scene(0.25),
    "glass-button": scene(0.25),
  },
};
