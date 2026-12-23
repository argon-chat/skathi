// The 0.15 post's clips of apps/blog-0-15: a chart that reorders and rolls its numbers, a drifting mesh
// gradient, and a list that follows the scroll position.
import type { SkApp } from "../../../packages/test/src/index";
import { until, type Driver } from "../driver";
import { DEMO_HANDLE } from "../handle";
import type { AppPlans } from "../record";
import { sleep } from "../win32";

const [W, H] = [900, 560];
const REST = { x: 640, y: 530 };

const show = (id: string) => async (app: SkApp) => {
  await app.eval(`(() => {
    if (!globalThis.__demo) {${DEMO_HANDLE}}
    return __clips.show(${JSON.stringify(id)});
  })()`);
};
const demo = (d: Driver, id: string) => d.center(`[data-demo="${id}"]`);

export const plans: AppPlans = {
  app: "blog-0-15",
  group: "blog-0-15",
  window: [W, H],
  clips: {
    motion: {
      poster: 0.02,
      show: show("motion"),
      async plan(d) {
        const start = Date.now();
        await sleep(400);
        await d.show(REST);
        await d.click(await demo(d, "tab-1"));
        await sleep(1000);
        await d.click(await demo(d, "tab-2"));
        await sleep(1100);
        await d.click(await demo(d, "sea"));
        await sleep(900);
        await d.click();
        await sleep(500);
        await d.click(await demo(d, "tab-0"));
        await sleep(300);
        await d.move(REST);
        await d.hide();
        await sleep(900);
        return { start, end: Date.now() };
      },
    },
    mesh: {
      poster: 0.3,
      show: show("mesh"),
      async plan() {
        const start = Date.now();
        await until(start, 8200);
        return { start, end: start + 8000 };
      },
    },
    scroll: {
      poster: 0.3,
      show: show("scroll"),
      async plan(d) {
        const start = Date.now();
        await sleep(400);
        await d.show({ x: 470, y: 300 });
        for (const direction of [1, -1]) {
          for (let i = 0; i < 8; i++) {
            await d.wheel(0, direction * 100);
            await sleep(260);
          }
          await sleep(700);
        }
        await d.hide();
        await sleep(400);
        return { start, end: Date.now() };
      },
    },
  },
};
