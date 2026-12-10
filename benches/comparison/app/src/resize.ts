import { createApp } from "vue";
import { appWindow } from "skathi:app";
import App from "./App.vue";

createApp(App, { autoScroll: false }).mount();

const sweep = {
  done: false,
  widths: new Set<number>(),
  intervals: [] as number[],
  run(steps: number) {
    this.done = false;
    this.widths.clear();
    this.intervals.length = 0;
    let previous: number | undefined;
    let step = 0;
    const advance = () => {
      const now = performance.now();
      if (previous !== undefined) this.intervals.push(now - previous);
      previous = now;
      this.widths.add(innerWidth);
      if (step === steps) {
        this.done = true;
        return;
      }
      const offset = 20 - Math.abs(20 - (step++ % 40));
      appWindow.setContentBounds({ width: 760 + 4 * offset, height: 520 + offset });
      requestAnimationFrame(advance);
    };
    requestAnimationFrame(advance);
  },
};
Object.assign(globalThis, { resizeSweep: sweep });
