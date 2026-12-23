// Clips of apps/css-guides for the anchor positioning and motion guides.
import type { SkApp } from "../../../packages/test/src/index";
import type { Driver } from "../driver";
import { DEMO_HANDLE } from "../handle";
import type { AppPlans } from "../record";
import { sleep } from "../win32";

const [W, H] = [900, 560];

const show = (id: string) => async (app: SkApp) => {
  await app.eval(`(() => {
    if (!globalThis.__demo) {${DEMO_HANDLE}}
    return __clips.show(${JSON.stringify(id)});
  })()`);
};
const demo = (d: Driver, id: string) => d.center(`[data-demo="${id}"]`);

async function scroll(d: Driver, steps: number, dy: number) {
  for (let i = 0; i < steps; i++) {
    await d.wheel(0, dy);
    await sleep(170);
  }
  await sleep(500);
}

export const plans: AppPlans = {
  app: "css-guides",
  group: "css-guides",
  window: [W, H],
  clips: {
    menu: {
      poster: 0.41,
      show: show("menu"),
      async plan(d) {
        const start = Date.now();
        await sleep(400);
        await d.show({ x: 470, y: 330 });
        await d.click(await demo(d, "more-1"));
        await sleep(900);
        await d.click(await demo(d, "more-5"));
        await sleep(700);
        await d.move({ x: 400, y: 300 });
        await scroll(d, 7, 60);
        await scroll(d, 7, -60);
        await d.click(await demo(d, "more-5"));
        await d.move({ x: 470, y: 330 });
        await d.hide();
        await sleep(400);
        return { start, end: Date.now() };
      },
    },
    tooltip: {
      poster: 0.45,
      show: show("tooltip"),
      async plan(d) {
        const start = Date.now();
        await sleep(400);
        await d.show({ x: 470, y: 420 });
        for (const id of ["undo", "bold", "find", "share", "saved", "words"]) {
          await d.move(await demo(d, id));
          await sleep(750);
        }
        await d.move({ x: 470, y: 420 });
        await d.hide();
        await sleep(400);
        return { start, end: Date.now() };
      },
    },
    tabs: {
      poster: 0.02,
      show: show("tabs"),
      async plan(d) {
        const start = Date.now();
        await sleep(400);
        await d.show({ x: 470, y: 500 });
        for (const i of [1, 2, 3, 0]) {
          await d.click(await demo(d, `tab-${i}`));
          await sleep(600);
        }
        await d.move({ x: 470, y: 500 });
        await d.hide();
        await sleep(400);
        return { start, end: Date.now() };
      },
    },
    panel: {
      poster: 0.3,
      show: show("panel"),
      async plan(d) {
        const press = async (rest: number) => {
          await d.down();
          await sleep(60);
          await d.up();
          await sleep(rest);
        };
        const start = Date.now();
        await sleep(400);
        await d.show({ x: 640, y: 530 });
        await d.move(await demo(d, "toggle"));
        await press(1400);
        await press(1400);
        await press(130);
        await press(1500);
        await d.move({ x: 640, y: 530 });
        await d.hide();
        await sleep(400);
        return { start, end: Date.now() };
      },
    },
  },
};
