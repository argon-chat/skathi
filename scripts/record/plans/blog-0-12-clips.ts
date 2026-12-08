// The 0.12 post's clips of apps/blog-0-12: the split line dragged between the plain and the traced image,
// and the scene in motion with its reflections and shadows following.
import { until } from "../driver";
import { DEMO_HANDLE } from "../handle";
import type { AppPlans } from "../record";
import { sleep } from "../win32";
import { prepareTracer, setScene } from "./blog-0-12";

const W = 1184;
const H = 704;
/** One turn of the moving pieces (`PERIOD` in apps/blog-0-12/src/scene.ts), ms. */
const TURN = 10_000;

export const plans: AppPlans = {
  app: "blog-0-12",
  group: "blog-0-12",
  window: [W, H],
  prepare: prepareTracer,
  clips: {
    split: {
      poster: 0.02,
      settle: 7000,
      async show(app) {
        await setScene(app, { view: "split", split: 0.5, moving: false });
        await app.eval(`(() => {\n${DEMO_HANDLE}\n  return "ok";\n})()`);
      },
      async plan(d) {
        const start = Date.now();
        const knob = { x: Math.round(W / 2), y: Math.round(H / 2) };
        const at = (f: number) => ({ x: Math.round(W * f), y: knob.y });
        await sleep(600);
        await d.show({ x: 760, y: 560 });
        await d.move(knob, 700);
        await d.down();
        await d.move(at(0.16), 1700);
        await sleep(500);
        await d.move(at(0.86), 2600);
        await sleep(500);
        await d.move(knob, 1500);
        await d.up();
        await d.move({ x: 760, y: 560 }, 700);
        await d.hide();
        await sleep(600);
        return { start, end: Date.now() };
      },
    },
    motion: {
      poster: 0.15,
      settle: 3000,
      async show(app) {
        await setScene(app, { view: "traced", moving: true, time: 0 });
      },
      async plan() {
        const start = Date.now();
        await until(start, TURN + 200);
        return { start, end: start + TURN };
      },
    },
  },
};
