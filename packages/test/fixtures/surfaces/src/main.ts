import { createApp, h, ref } from "@skathi-native/runtime";
import { appHost } from "skathi:app";

const count = ref(0);
Object.assign(globalThis, {
  show: (n: number) => (count.value = n),
  hostCall: (name: string, ...args: unknown[]) => appHost.call(name, ...args),
});

const SIDE = 120;
const COLUMNS = 8;

createApp({
  render: () =>
    h(
      "div",
      { id: "root", style: "position: absolute; inset: 0; background: #ffffff" },
      Array.from({ length: count.value }, (_, i) =>
        h("sk-surface", {
          key: i,
          name: `many-${i}`,
          style:
            `position: absolute; left: ${(i % COLUMNS) * SIDE}px; top: ${Math.floor(i / COLUMNS) * SIDE}px; ` +
            `width: ${SIDE - 8}px; height: ${SIDE - 8}px`,
        }),
      ),
    ),
}).mount();
